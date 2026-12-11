//! Account-scoped native Monero actor. Passwords travel over private pipes, never argv/RPC.
use crate::{credentials, lan_sync, monero_settings::Settings, storage::Store};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use gtk::gio;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroizing;
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Serialize, Deserialize)]
pub struct ClaimInfo {
    pub amount: u64,
    pub peer: String,
    pub note: String,
    pub state: String,
    #[serde(default)]
    pub hashes: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub network: String,
    pub address: String,
    #[serde(default)]
    pub restore_height: u64,
    #[serde(default)]
    pub max_index: u64,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub node: String,
    #[serde(default)]
    pub needs_rescan: bool,
    #[serde(default)]
    pub claim: Option<ClaimInfo>,
}
#[derive(Clone, Default, Deserialize)]
pub struct Snapshot {
    pub address: String,
    pub balance: String,
    pub unlocked: String,
    pub height: u64,
    pub target: u64,
    pub scanned: bool,
    pub max_index: u64,
    pub restore_height: u64,
    pub transactions: Vec<Value>,
    pub total_transactions: usize,
}
#[derive(Clone, Default)]
pub struct Status {
    pub busy: bool,
    pub scanning: bool,
    pub height: u64,
    pub target: u64,
    pub message: String,
    pub snapshot: Option<Snapshot>,
    pub pending: Vec<Value>,
}
fn hash(value: &str) -> String {
    crate::crypto::lifecycle::hex(&openssl::sha::sha256(value.as_bytes()))
}
fn directory(owner: &str, record: &Record) -> PathBuf {
    crate::crypto::lifecycle::root()
        .join("wallets")
        .join(hash(owner))
        .join(&record.network)
        .join(&record.id)
}
fn path(owner: &str, record: &Record) -> PathBuf {
    directory(owner, record).join("wallet")
}
fn service(record: &Record) -> String {
    format!("monero-wallet-{}", &hash(&record.id)[..24])
}
fn prefix(owner: &str) -> String {
    format!("monero-local:{}:", hash(owner))
}
fn validate_record(owner: &str, record: &Record) -> Result<()> {
    if crate::protocol::bare(owner).ok().as_deref() != Some(owner)
        || network(&record.network).is_err()
        || record.id.is_empty()
        || record.id.len() > 64
        || !record
            .id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b'-')
        || record.max_index > 10000
        || record.name.is_empty()
        || record.name.len() > 320
        || record.name.chars().any(char::is_control)
        || (!record.address.is_empty()
            && !monogram_sync::profile::monero_address(&record.network, &record.address))
    {
        return Err("Invalid wallet metadata. Saved wallet files were retained.".into());
    }
    Ok(())
}
fn save_record(owner: &str, record: &Record) -> Result<()> {
    save_record_kind(owner, record, false)
}
fn save_record_kind(owner: &str, record: &Record, from_sync: bool) -> Result<()> {
    use rusqlite::OptionalExtension;
    validate_record(owner, record)?;
    let mut store = Store::open(false).map_err(|_| "Could not open the wallet registry.")?;
    let transaction = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| "The wallet registry is busy. Retry this operation.")?;
    let key = format!("{}{}", prefix(owner), record.id);
    let old: Option<String> = transaction
        .query_row("SELECT value FROM preferences WHERE key=?", [&key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|_| "Could not read wallet metadata.")?;
    let mut merged = record.clone();
    if let Some(old) = old.and_then(|s| serde_json::from_str::<Record>(&s).ok()) {
        if !old.address.is_empty() && !merged.address.is_empty() && old.address != merged.address {
            return Err("Wallet identity changed. Existing files were retained.".into());
        }
        if merged.address.is_empty() {
            merged.address = old.address.clone();
        }
        if old.max_index > merged.max_index {
            merged.max_index = old.max_index;
            merged.needs_rescan = old.needs_rescan || !from_sync;
        } else if from_sync && merged.max_index > old.max_index {
            merged.needs_rescan = true;
        }
        if !old.address.is_empty() {
            merged.restore_height = old.restore_height.min(merged.restore_height);
        }
        if !from_sync {
            merged.name = old.name;
            if !old.node.is_empty() {
                merged.node = old.node;
            }
        }
    }
    let encoded = serde_json::to_string(&merged).map_err(|_| "Invalid wallet metadata.")?;
    transaction.execute("INSERT INTO preferences(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",rusqlite::params![key,encoded]).map_err(|_|"Could not save wallet metadata.")?;
    transaction
        .commit()
        .map_err(|_| "Could not commit wallet metadata.".into())
}
fn fresh_record(owner: &str, fallback: &Record) -> Record {
    Store::open(false)
        .ok()
        .and_then(|store| {
            serde_json::from_str(&store.pref(&format!("{}{}", prefix(owner), fallback.id), "{}"))
                .ok()
        })
        .unwrap_or_else(|| fallback.clone())
}
pub fn records(store: &Store, owner: &str, network: &str) -> Vec<Record> {
    let mut records: Vec<Record> = lan_sync::public_records(store, &prefix(owner))
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(|r: &Record| r.network == network && validate_record(owner, r).is_ok())
        .collect();
    for value in lan_sync::public_records(store, &format!("synced-wallet:{owner}:")) {
        let address = value["address"].as_str().unwrap_or("");
        if value["network"].as_str() != Some(network)
            || records.iter().any(|r| r.address == address)
        {
            continue;
        }
        records.push(Record {
            id: hash(address)[..32].into(),
            name: value["name"].as_str().unwrap_or("Wallet").into(),
            network: network.into(),
            address: address.into(),
            restore_height: value["height"].as_u64().unwrap_or(0),
            max_index: value["max_index"].as_u64().unwrap_or(0),
            node: value["node"].as_str().unwrap_or("").into(),
            local: false,
            needs_rescan: false,
            claim: None,
        });
    }
    records.retain(|r| r.claim.is_none());
    records.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    records
}
pub(crate) fn apply_synced_metadata(store: &Store, owner: &str, value: &Value) -> Result<()> {
    for entry in lan_sync::public_records(store, &prefix(owner)) {
        let Ok(mut record) = serde_json::from_value::<Record>(entry) else {
            continue;
        };
        if !record.local || value["address"] != record.address || value["network"] != record.network
        {
            continue;
        }
        let maximum = value["max_index"].as_u64().unwrap_or(0);
        if maximum > record.max_index {
            record.max_index = maximum;
            record.needs_rescan = true;
        }
        if let Some(name) = value["name"].as_str() {
            record.name = name.into();
        }
        if let Some(node) = value["node"].as_str().filter(|n| !n.is_empty()) {
            record.node = node.into();
        }
        save_record_kind(owner, &record, true)?;
    }
    Ok(())
}
pub use crate::monero_amount::{atomic, xmr};
pub fn network(value: &str) -> Result<u8> {
    match value {
        "MAINNET" => Ok(0),
        "TESTNET" => Ok(1),
        "STAGENET" => Ok(2),
        _ => Err("Choose a valid Monero network.".into()),
    }
}
struct Session {
    child: Child,
    output: BufReader<ChildStdout>,
    input: Arc<Mutex<ChildStdin>>,
    serial: u64,
    _lock: fs::File,
}
impl Session {
    fn new(owner: &str, record: &Record) -> Result<Self> {
        validate_record(owner, record)?;
        let helper = option_env!("MONOGRAM_WALLET_HELPER")
            .ok_or("The native Monero engine is not packaged.")?;
        let sandbox = option_env!("MONOGRAM_BWRAP").ok_or("The wallet sandbox is not packaged.")?;
        let directory = directory(owner, record);
        private_directory(&directory)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .open(directory.join("session.lock"))
            .map_err(|_| "Could not lock this wallet.")?;
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(
                "This wallet is already open in another operation. Close it before reopening."
                    .into(),
            );
        }
        let mut command = Command::new(sandbox);
        command
            .args([
                "--unshare-all",
                "--share-net",
                "--new-session",
                "--clearenv",
                "--ro-bind",
                "/nix/store",
                "/nix/store",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--ro-bind",
                "/etc/resolv.conf",
                "/etc/resolv.conf",
                "--ro-bind",
                "/etc/hosts",
                "/etc/hosts",
            ])
            .arg("--bind")
            .arg(&directory)
            .arg(&directory)
            .arg("--chdir")
            .arg(&directory)
            .args([
                "--setenv", "HOME", "/tmp", "--setenv", "LANG", "C.UTF-8", "--", helper,
            ]);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Could not start the sandboxed Monero engine.")?;
        let input = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(Self {
            child,
            input,
            output,
            serial: 0,
            _lock: lock,
        })
    }
    fn request(&mut self, mut command: Value, state: &Mutex<Status>) -> Result<Value> {
        self.serial += 1;
        command["id"] = self.serial.into();
        let mut bytes =
            Zeroizing::new(serde_json::to_vec(&command).map_err(|_| "Invalid wallet request.")?);
        wipe_json(&mut command);
        bytes.push(b'\n');
        self.input
            .lock()
            .unwrap()
            .write_all(&bytes)
            .map_err(|_| "The wallet engine stopped. Saved wallet files were retained.")?;
        loop {
            let mut line = Zeroizing::new(Vec::new());
            let n = self
                .output
                .by_ref()
                .take(2 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut line)
                .map_err(|_| "The wallet engine could not return a result.")?;
            if n == 0 || line.len() > 2 * 1024 * 1024 {
                return Err("The wallet engine stopped or returned an oversized result. Check activity before retrying any payment.".into());
            }
            let mut result: Value =
                serde_json::from_slice(&line).map_err(|_| "Invalid wallet engine response.")?;
            if result["event"] == "progress" {
                let mut s = state.lock().unwrap();
                s.height = result["height"].as_u64().unwrap_or(0);
                s.target = result["target"].as_u64().unwrap_or(0);
                continue;
            }
            if result["id"].as_u64() != Some(self.serial) {
                return Err("Wallet response did not match this operation.".into());
            }
            if let Some(error) = result["error"].as_str() {
                return Err(error.into());
            }
            return Ok(result["result"].take());
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.try_wait(); /* Closing stdin lets the helper stop, save, and exit independently. */
    }
}
fn wipe_json(value: &mut Value) {
    match value {
        Value::String(s) => {
            use zeroize::Zeroize;
            s.zeroize();
        }
        Value::Array(a) => {
            for v in a {
                wipe_json(v)
            }
        }
        Value::Object(o) => {
            for v in o.values_mut() {
                wipe_json(v)
            }
        }
        _ => {}
    }
}
pub struct Controller {
    pub owner: String,
    pub record: Mutex<Record>,
    pub status: Mutex<Status>,
    session: Mutex<Option<Session>>,
    input: Mutex<Option<Arc<Mutex<ChildStdin>>>>,
    cancelled: AtomicBool,
    pub closed: AtomicBool,
    pub auto_paused: AtomicBool,
    pub review: AtomicBool,
    pub auto_running: AtomicBool,
}
impl Controller {
    pub fn new(owner: &str, record: Record) -> Arc<Self> {
        Arc::new(Self {
            owner: owner.into(),
            record: Mutex::new(record),
            status: Mutex::new(Status::default()),
            session: Mutex::new(None),
            input: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            auto_paused: AtomicBool::new(false),
            review: AtomicBool::new(false),
            auto_running: AtomicBool::new(false),
        })
    }
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        {
            let mut status = self.status.lock().unwrap();
            if status.scanning {
                status.message = "Stopping scan and saving progress…".into();
            }
        }
        if let Some(input) = self.input.lock().unwrap().as_ref() {
            let _ = input.lock().unwrap().write_all(b"{\"op\":\"stop\"}\n");
        }
    }
    pub fn shutdown(self: &Arc<Self>) {
        self.closed.store(true, Ordering::Release);
        self.auto_paused.store(true, Ordering::Release);
        self.stop();
        let this = self.clone();
        gio::spawn_blocking(move || {
            let mut guard = this.session.lock().unwrap();
            if let Some(session) = guard.as_mut() {
                let _ = session.request(json!({"op":"close"}), &this.status);
            }
            this.input.lock().unwrap().take();
            guard.take();
            this.status.lock().unwrap().snapshot = None;
        });
    }
    pub fn status(&self) -> Status {
        if self.closed.load(Ordering::Acquire) {
            return Status {
                message: "Wallet locked.".into(),
                ..Default::default()
            };
        }
        self.status.lock().unwrap().clone()
    }
    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.status.lock().unwrap().snapshot.is_some()
    }
    fn start_status(&self, message: &str, scanning: bool) {
        let mut s = self.status.lock().unwrap();
        s.busy = true;
        s.scanning = scanning;
        s.message = message.into();
    }
    fn finish(&self, result: &Result<Value>) {
        let mut s = self.status.lock().unwrap();
        s.busy = false;
        s.scanning = false;
        match result {
            Err(error) => s.message = error.clone(),
            Ok(value) => {
                if let Ok(snapshot) = serde_json::from_value::<Snapshot>(value.clone()) {
                    s.height = snapshot.height;
                    s.target = snapshot.target;
                    s.snapshot = Some(snapshot);
                }
                s.message = if value["stopped"] == true {
                    "Scan stopped. Progress saved.".into()
                } else if s.snapshot.as_ref().is_some_and(|s| s.scanned) {
                    "Wallet is up to date.".into()
                } else {
                    "Unlocked. Updating your wallet…".into()
                };
            }
        }
    }
    pub async fn request(self: &Arc<Self>, command: Value, message: &str) -> Result<Value> {
        if self.closed.load(Ordering::Acquire) {
            return Err("This wallet was locked. Reopen it before continuing.".into());
        }
        if (command["op"] == "prepare" || command["op"] == "sweep")
            && !self.status.lock().unwrap().pending.is_empty()
        {
            return Err("A previous broadcast is uncertain. Scan to confirm its transaction before preparing another payment.".into());
        }
        let operation = command["op"].as_str().unwrap_or("").to_owned();
        self.start_status(message, false);
        let this = self.clone();
        let result=gio::spawn_blocking(move||{
            let mut guard=this.session.lock().unwrap();
            if command["op"]=="prepare"||command["op"]=="receive" {
                let record=this.record.lock().unwrap().clone();let fresh=fresh_record(&this.owner,&record);
                if fresh.max_index>record.max_index||fresh.needs_rescan {
                    if let Some(snapshot)=this.status.lock().unwrap().snapshot.as_mut(){snapshot.scanned=false;}
                    return Err("Receiving addresses changed on another device. Reopen and scan this wallet first.".into());
                }
            }
            if command["op"]=="commit"&&this.cancelled.load(Ordering::Acquire){return Ok(json!({"status":"not_sent","reason":"wallet_locked"}));}
            guard.as_mut().ok_or("Unlock a wallet first.")?.request(command,&this.status)
        }).await.map_err(|_|"Wallet worker stopped.".to_string()).and_then(|r|r);
        if matches!(operation.as_str(), "prepare" | "sweep") && result.is_ok() {
            self.review.store(true, Ordering::Release);
        }
        if matches!(operation.as_str(), "commit" | "cancel") {
            self.review.store(false, Ordering::Release);
        }
        self.finish(&result);
        result
    }
    pub async fn open(self: &Arc<Self>, settings: Settings) -> Result<Value> {
        if self.closed.load(Ordering::Acquire) {
            return Err("This wallet session was closed. Unlock a new session.".into());
        }
        self.cancelled.store(false, Ordering::Release);
        self.auto_paused.store(false, Ordering::Release);
        self.start_status("Unlocking wallet…", false);
        let this = self.clone();
        let result=async {
   let mut record=this.record.lock().unwrap().clone();network(&record.network)?;
   if record.network==settings.network&&!settings.daemon.is_empty(){record.node=settings.daemon.clone();}
   let password=if record.local{credentials::load_service(&this.owner,&service(&record)).await.map_err(|e|e.to_string())?.ok_or("The wallet unlock key is missing from the system keyring.")?}else{
    let mesh=lan_sync::start().await?;let owner=this.owner.clone();let address=record.address.clone();let expected_network=record.network.clone();
    let (password,keys,maximum,height)=gio::spawn_blocking(move||{
     let store=mesh.store.lock().unwrap();if store.state.excluded.contains(&owner){return Err("This account is excluded from Device Sync.".into());}
     let key=lan_sync::key("wallet",&owner,&address);let meta=store.state.objects.get(&key).ok_or("Paired wallet capsule is not available. Reconnect Device Sync.")?;
     let mut data=Zeroizing::new(Vec::new());store.transfer(meta).send(&mut *data)?;
     let mut value:Value=serde_json::from_slice(&data).map_err(|_|"Invalid wallet capsule.")?;monogram_sync::profile::validate("wallet",&owner,&address,&value)?;
     let password=match value["password"].take(){Value::String(s)=>Zeroizing::new(s),_=>return Err("Missing wallet password.".into())};
     let encoded=match value["keys"].take(){Value::String(s)=>Zeroizing::new(s),_=>return Err("Missing encrypted wallet keys.".into())};
     let keys=Zeroizing::new(B64.decode(encoded.as_bytes()).map_err(|_|"Invalid encrypted wallet keys.")?);
     if value["network"]!=expected_network{return Err("Wallet capsule belongs to a different network.".into());}Ok::<_,String>((password,keys,value["max_index"].as_u64().unwrap_or(0),value["height"].as_u64().unwrap_or(0)))
    }).await.map_err(|_|"Wallet import worker stopped.")??;
    record.max_index=record.max_index.max(maximum);record.restore_height=height;
    let owner=this.owner.clone();let existing_record=record.clone();let expected=keys.clone();
    gio::spawn_blocking(move||{let file=path(&owner,&existing_record).with_extension("keys");if file.exists(){let bytes=fs::read(file).map_err(|_|"Could not inspect existing encrypted wallet keys.")?;if bytes!=*expected{return Err("Existing wallet keys differ from this capsule. They were not overwritten.".into());}}Ok::<_,String>(())}).await.map_err(|_|"Wallet import worker stopped.")??;
    credentials::save_service(&this.owner,&service(&record),password.clone()).await.map_err(|e|e.to_string())?;
    let owner=this.owner.clone();let record=record.clone();gio::spawn_blocking(move||{private_directory(&directory(&owner,&record))?;let file=path(&owner,&record).with_extension("keys");if file.exists(){return Ok(());}let temporary=file.with_extension(format!("keys-{}",uuid::Uuid::new_v4()));let result:Result<()>=(||{let mut out=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary).map_err(|_|"Could not stage encrypted wallet keys.")?;out.write_all(&keys).and_then(|_|out.sync_all()).map_err(|_|"Could not save imported wallet keys.")?;fs::hard_link(&temporary,&file).map_err(|_|"Existing wallet keys were not overwritten.")?;fs::File::open(file.parent().unwrap()).and_then(|dir|dir.sync_all()).map_err(|_|"Could not sync imported wallet keys.".into())})();let _=fs::remove_file(temporary);result}).await.map_err(|_|"Wallet import worker stopped.")??;
    password
   };
   let owner=this.owner.clone();let record=record.clone();let this=this.clone();gio::spawn_blocking(move||{
    private_directory(&directory(&owner,&record))?;
    if !record.local {let mut imported=record.clone();imported.local=true;save_record(&owner,&imported)?;*this.record.lock().unwrap()=imported;}
    let mut session=Session::new(&owner,&record)?;
    let result=session.request(json!({"op":"open","path":path(&owner,&record),"password":password.as_str(),"network":network(&record.network)?,"max_index":record.max_index,"expected_address":record.address}),&this.status)?;
    if this.cancelled.load(Ordering::Acquire){return Err("Wallet unlock cancelled.".into());}
    let mut local=record;local.local=true;update_record(&mut local,&result);save_record(&owner,&local)?;let pending=pending_payments(&owner,&local,&result).unwrap_or_else(journal_error);*this.record.lock().unwrap()=local;this.status.lock().unwrap().pending=pending;
    *this.input.lock().unwrap()=Some(session.input.clone());*this.session.lock().unwrap()=Some(session);Ok(result)
   }).await.map_err(|_|"Wallet open worker stopped.".to_string())?
  }.await;
        self.finish(&result);
        let _ = settings;
        result
    }
    pub async fn create(
        owner: &str,
        name: &str,
        settings: Settings,
        seed: Option<Zeroizing<String>>,
        passphrase: Zeroizing<String>,
        height: u64,
    ) -> Result<Arc<Self>> {
        Self::create_kind(owner, name, settings, seed, passphrase, height, None, None).await
    }
    async fn create_kind(
        owner: &str,
        name: &str,
        settings: Settings,
        seed: Option<Zeroizing<String>>,
        passphrase: Zeroizing<String>,
        height: u64,
        claim: Option<ClaimInfo>,
        expected: Option<String>,
    ) -> Result<Arc<Self>> {
        crate::monero_settings::validate(&settings).map_err(String::from)?;
        network(&settings.network)?;
        let name = name.trim();
        if name.is_empty() || name.len() > 320 || name.chars().any(char::is_control) {
            return Err("Enter a wallet name.".into());
        }
        let mut random = [0u8; 32];
        openssl::rand::rand_bytes(&mut random).map_err(|_| "Secure randomness is unavailable.")?;
        let password = Zeroizing::new(crate::crypto::lifecycle::hex(&random));
        use zeroize::Zeroize;
        random.zeroize();
        let record = Record {
            id: expected
                .as_ref()
                .map(|a| hash(&format!("{}:{}", settings.network, a)))
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: name.into(),
            network: settings.network.clone(),
            address: String::new(),
            restore_height: height,
            max_index: 0,
            node: settings.daemon.clone(),
            local: true,
            needs_rescan: false,
            claim,
        };
        credentials::save_service(owner, &service(&record), password.clone())
            .await
            .map_err(|e| e.to_string())?;
        let node_password = credentials::load_service(
            owner,
            &crate::monero_settings::credential_service(&settings.daemon),
        )
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| Zeroizing::new(String::new()));
        let this = Self::new(owner, record);
        let worker = this.clone();
        let result=gio::spawn_blocking(move||{
   let mut record=worker.record.lock().unwrap().clone();private_directory(&directory(&worker.owner,&record))?;save_record(&worker.owner,&record)?;
   let mut session=Session::new(&worker.owner,&record)?;let mut command=json!({"op":if seed.is_some(){"restore"}else{"create"},"path":path(&worker.owner,&record),"password":password.as_str(),"network":network(&record.network)?,"node":settings.daemon,"username":settings.username,"node_password":node_password.as_str(),"restore_height":height});
   if record.claim.is_some(){command["legacy"]=true.into();}
   if let Some(expected)=expected{command["expected_address"]=expected.into();}
   if let Some(seed)=seed{let count=seed.split_whitespace().count();if count!=16&&count!=25{return Err("Use 16 Polyseed or 25 Monero recovery words.".into());}command["seed"]=seed.as_str().into();command["passphrase"]=passphrase.as_str().into();command["polyseed"]=(count==16).into();}
   let value=session.request(command,&worker.status)?;update_record(&mut record,&value);save_record(&worker.owner,&record)?;*worker.record.lock().unwrap()=record;
   *worker.input.lock().unwrap()=Some(session.input.clone());*worker.session.lock().unwrap()=Some(session);Ok(value)
  }).await.map_err(|_|"Wallet creation worker stopped.".to_string()).and_then(|r|r);
        this.finish(&result);
        result?;
        this.publish().await?;
        Ok(this)
    }
    pub async fn scan(self: &Arc<Self>, settings: Settings) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err("This wallet was locked.".into());
        }
        if self.review.load(Ordering::Acquire) {
            return Err("Finish the current payment review first.".into());
        }
        crate::monero_settings::validate(&settings).map_err(String::from)?;
        let password = credentials::load_service(
            &self.owner,
            &crate::monero_settings::credential_service(&settings.daemon),
        )
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| Zeroizing::new(String::new()));
        self.cancelled.store(false, Ordering::Release);
        self.start_status("Connecting to Monero node…", true);
        let this = self.clone();
        let result=gio::spawn_blocking(move||{
   let mut guard=this.session.lock().unwrap();let session=guard.as_mut().ok_or("Unlock a wallet first.")?;
   session.request(json!({"op":"connect","node":settings.daemon,"username":settings.username,"node_password":password.as_str()}),&this.status)?;
   let mut rescan=this.record.lock().unwrap().needs_rescan;
   loop{if this.closed.load(Ordering::Acquire)||this.cancelled.load(Ordering::Acquire){return Ok(json!({"stopped":true}));}
    this.status.lock().unwrap().message="Scanning blockchain…".into();let value=session.request(json!({"op":"scan","rescan":rescan}),&this.status)?;
    if value["rescan_started"]==true{let mut record=this.record.lock().unwrap();record.needs_rescan=false;save_record(&this.owner,&record)?;rescan=false;}
    if let Ok(snapshot)=serde_json::from_value::<Snapshot>(value.clone()){let mut s=this.status.lock().unwrap();s.height=snapshot.height;s.target=snapshot.target;s.snapshot=Some(snapshot);}
    if value["checkpoint"]!=true||this.cancelled.load(Ordering::Acquire){return Ok(value);}
   }
  }).await.map_err(|_|"Wallet scan worker stopped.".to_string()).and_then(|r|r);
        self.finish(&result);
        let value = result?;
        let this = self.clone();
        gio::spawn_blocking(move || {
            let record = this.record.lock().unwrap().clone();
            let pending =
                pending_payments(&this.owner, &record, &value).unwrap_or_else(journal_error);
            this.status.lock().unwrap().pending = pending;
            Ok::<_, String>(())
        })
        .await
        .map_err(|_| "Payment journal worker stopped.")??;
        self.publish().await
    }
    pub async fn receive(self: &Arc<Self>) -> Result<String> {
        let value = self
            .request(
                json!({"op":"receive"}),
                "Creating a fresh receiving address…",
            )
            .await?;
        let address = value["address"]
            .as_str()
            .ok_or("The wallet did not return a receiving address.")?
            .to_owned();
        let this = self.clone();
        let maximum = value["max_index"]
            .as_u64()
            .ok_or("Missing receiving address index.")?;
        let address_copy = address.clone();
        gio::spawn_blocking(move || {
            let mut record = this.record.lock().unwrap();
            record.max_index = record.max_index.max(maximum);
            save_record(&this.owner, &record)?;
            let store = Store::open(false).map_err(|_| "Could not record receiving address.")?;
            store
                .set_pref(
                    &format!("monero-receiving:{}:{}", this.owner, address_copy),
                    "true",
                )
                .map_err(|_| "Could not record receiving address.".to_owned())
        })
        .await
        .map_err(|_| "Could not save receiving address metadata.")??;
        self.publish().await?;
        Ok(address)
    }
    pub async fn publish(self: &Arc<Self>) -> Result<()> {
        let Some(mesh) = lan_sync::current() else {
            return Ok(());
        };
        let record = self.record.lock().unwrap().clone();
        if record.claim.is_some() {
            return Ok(());
        }
        let owner = self.owner.clone();
        let password = credentials::load_service(&owner, &service(&record))
            .await
            .map_err(|e| e.to_string())?
            .ok_or("The wallet unlock key is missing.")?;
        let this = self.clone();
        gio::spawn_blocking(move||{
            let _actor=this.session.lock().unwrap();
            let mut record=fresh_record(&owner,&record);
            let store=Store::open(false).map_err(|_|"Could not read Monero settings.")?;
            if let Ok(settings)=serde_json::from_str::<Settings>(&store.pref(&format!("monero-settings:{owner}"),"{}")) {
                if settings.network==record.network&&!settings.daemon.is_empty(){record.node=settings.daemon;}
            }
            let bytes=Zeroizing::new(fs::read(path(&owner,&record).with_extension("keys")).map_err(|_|"Could not read encrypted wallet keys.")?);
            if bytes.len()>4*1024*1024{return Err("Wallet keys exceed Device Sync's size limit.".into());}
            let value=json!({"name":record.name,"network":record.network,"address":record.address,"keys":B64.encode(&bytes),"password":password.as_str(),"height":record.restore_height,"max_index":record.max_index,"node":record.node});
            lan_sync::publish_json(&mesh,"wallet",&owner,&record.address,value)
        }).await.map_err(|_|"Wallet sync worker stopped.".to_string())?
    }
    pub async fn create_claim(
        self: &Arc<Self>,
        config: Settings,
        amount: u64,
        peer: String,
        note: String,
    ) -> Result<Arc<Self>> {
        let height = self
            .status()
            .snapshot
            .filter(|s| s.scanned)
            .ok_or("Unlock and sync your wallet first.")?
            .height
            .saturating_sub(20);
        let info = ClaimInfo {
            amount,
            peer,
            note: crate::monero_payment::note(&note)?,
            state: "unfunded".into(),
            hashes: vec![],
        };
        Self::create_kind(
            &self.owner,
            "Payment link",
            config,
            None,
            Zeroizing::new(String::new()),
            height,
            Some(info),
            None,
        )
        .await
    }
    pub async fn restore_claim(
        owner: &str,
        config: Settings,
        claim: crate::monero_payment::Claim,
    ) -> Result<Arc<Self>> {
        if claim.payment.network != config.network {
            return Err("This link uses a different Monero network.".into());
        }
        let address = claim.payment.address.clone();
        let claim_id = claim.id();
        let network = config.network.clone();
        let owner_copy = owner.to_owned();
        let existing = gio::spawn_blocking(move || {
            let store = Store::open(false).map_err(|_| "Could not read payment links.")?;
            Ok::<_, String>(
                claim_records(&store, &owner_copy, &network)
                    .into_iter()
                    .find(|r| r.address == address || r.id == claim_id),
            )
        })
        .await
        .map_err(|_| "Payment link worker stopped.")??;
        if let Some(mut record) = existing {
            if record.address.is_empty() {
                record.address = claim.payment.address.clone();
            }
            let wallet = Self::new(owner, record);
            wallet.open(config).await?;
            return Ok(wallet);
        }
        let info = ClaimInfo {
            amount: claim.payment.amount.ok_or("Link amount missing.")?,
            peer: String::new(),
            note: claim.payment.note,
            state: "received".into(),
            hashes: vec![],
        };
        Self::create_kind(
            owner,
            "Received payment link",
            config,
            Some(claim.seed),
            Zeroizing::new(String::new()),
            claim.height,
            Some(info),
            Some(claim.payment.address),
        )
        .await
    }
    pub async fn claim_state(self: &Arc<Self>, state: &str, hashes: Vec<String>) -> Result<()> {
        let this = self.clone();
        let state = state.to_owned();
        gio::spawn_blocking(move || {
            let mut record = this.record.lock().unwrap();
            let info = record.claim.as_mut().ok_or("Not a payment link.")?;
            info.state = state;
            info.hashes = hashes;
            save_record(&this.owner, &record)
        })
        .await
        .map_err(|_| "Could not save payment link status.")?
    }
    pub async fn claim_body(self: &Arc<Self>) -> Result<Zeroizing<String>> {
        let record = self.record.lock().unwrap().clone();
        let info = record.claim.ok_or("Not a payment link.")?;
        if info.state != "broadcast" && info.state != "received" {
            return Err("Funding must be confirmed before sharing this link. Inspect its saved transaction IDs first.".into());
        }
        let mut value = self
            .request(json!({"op":"seed"}), "Opening retained payment link…")
            .await?;
        if value["polyseed"] == true {
            return Err("Claim links require Legacy recovery words.".into());
        }
        let seed = match value["seed"].take() {
            Value::String(s) => Zeroizing::new(s),
            _ => return Err("Claim recovery words unavailable.".into()),
        };
        crate::monero_payment::Claim::new(
            crate::monero_payment::Payment::new(&record.address, Some(info.amount), "")?,
            record.restore_height,
            seed,
        )?
        .body(&info.note)
    }
    pub async fn commit(self: &Arc<Self>, quote: Value) -> Result<Value> {
        let record = self.record.lock().unwrap().clone();
        let owner = self.owner.clone();
        let quote_copy = quote.clone();
        let journal = gio::spawn_blocking(move || {
            let dir = directory(&owner, &record).join("payments");
            private_directory(&dir)?;
            let journal = dir.join(format!("{}.json", uuid::Uuid::new_v4()));
            let value = json!({"status":"broadcasting","quote":quote_copy,"wallet":record.address});
            durable_new(
                &journal,
                &serde_json::to_vec(&value).map_err(|_| "Could not encode payment journal.")?,
            )?;
            Ok::<_, String>(journal)
        })
        .await
        .map_err(|_| "Payment journal worker stopped.")??;
        self.status.lock().unwrap().pending.push(quote.clone());
        let result = self
            .request(
                json!({"op":"commit","quote":quote["quote"]}),
                "Sending payment…",
            )
            .await;
        let status = result
            .as_ref()
            .ok()
            .and_then(|v| v["status"].as_str())
            .unwrap_or("unknown")
            .to_owned();
        let accepted = status == "broadcast" || status == "not_sent";
        gio::spawn_blocking(move||durable_new(&journal.with_extension("result.json"),&serde_json::to_vec(&json!({"status":status})).unwrap())).await.map_err(|_|"Payment may have been broadcast, but its status could not be saved. Check activity; do not resend.")?.map_err(|_|"Payment may have been broadcast, but its status could not be saved. Check activity; do not resend.")?;
        if accepted {
            self.status
                .lock()
                .unwrap()
                .pending
                .retain(|p| p["hashes"] != quote["hashes"]);
        }
        result
    }
}
fn journal_error(error: String) -> Vec<Value> {
    vec![json!({"journal_error":error,"hashes":[]})]
}
fn pending_payments(owner: &str, record: &Record, snapshot: &Value) -> Result<Vec<Value>> {
    let directory = directory(owner, record).join("payments");
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut pending = Vec::new();
    let mut count = 0;
    for entry in fs::read_dir(directory)
        .map_err(|_| "Could not inspect payment journals. Sending remains locked.")?
    {
        let file = entry
            .map_err(|_| "Could not inspect a payment journal.")?
            .path();
        let name = file.file_name().unwrap().to_string_lossy();
        if !name.ends_with(".json") || name.ends_with(".result.json") {
            continue;
        }
        count += 1;
        if count > 10000 {
            return Err("Payment history needs maintenance before another send.".into());
        }
        if fs::metadata(&file)
            .map_err(|_| "Could not inspect payment journal size.")?
            .len()
            > 16384
        {
            return Err(
                "An oversized payment journal needs inspection. Sending remains locked.".into(),
            );
        }
        let value: Value = serde_json::from_slice(
            &fs::read(&file).map_err(|_| "Could not read payment journal.")?,
        )
        .map_err(|_| "An incomplete payment journal needs inspection. Sending remains locked.")?;
        let status: Value = fs::read(file.with_extension("result.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        if status["status"] == "broadcast" || status["status"] == "not_sent" {
            continue;
        }
        let quote = &value["quote"];
        let hashes = quote["hashes"]
            .as_array()
            .ok_or("Invalid payment journal hashes.")?;
        if hashes.is_empty() {
            return Err(
                "A payment journal has no transaction identifiers. Sending remains locked.".into(),
            );
        }
        let confirmed = hashes.iter().all(|hash| {
            snapshot["transactions"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["hash"] == *hash
                        && row["confirmations"].as_u64().unwrap_or(0) > 0
                        && row["failed"] != true
                })
            })
        });
        if !confirmed {
            pending.push(quote.clone());
        }
    }
    Ok(pending)
}
fn update_record(record: &mut Record, value: &Value) {
    if let Some(address) = value["address"].as_str() {
        record.address = address.into();
    }
    if let Some(height) = value["restore_height"].as_u64() {
        record.restore_height = height;
    }
    if let Some(index) = value["max_index"].as_u64() {
        record.max_index = index;
    }
}
fn private_directory(path: &std::path::Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| "Could not create private wallet storage.")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Could not protect wallet storage.".into())
}
fn durable_new(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Could not create payment journal. Nothing was sent.")?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "Could not save payment journal. Nothing was sent.")?;
    fs::File::open(path.parent().unwrap())
        .and_then(|d| d.sync_all())
        .map_err(|_| "Could not sync payment journal. Nothing was sent.".into())
}

pub fn claim_records(store: &Store, owner: &str, network: &str) -> Vec<Record> {
    let mut out: Vec<Record> = lan_sync::public_records(store, &prefix(owner))
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(|r: &Record| {
            r.network == network && r.claim.is_some() && validate_record(owner, r).is_ok()
        })
        .collect();
    out.sort_by(|a, b| b.id.cmp(&a.id));
    out
}
