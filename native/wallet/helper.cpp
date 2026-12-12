// SPDX-License-Identifier: GPL-3.0-or-later
// Wallet operations follow Monogram Android's wallet_jni.cpp; crypto stays in Monero.
#include "wallet2_api.h"
#include <nlohmann/json.hpp>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <csignal>
#include <deque>
#include <filesystem>
#include <iostream>
#include <mutex>
#include <thread>
#include <sys/resource.h>
#include <sys/stat.h>
namespace tools { void set_max_concurrency(unsigned); } // Exact pinned Monero common/util.h API.
using J = nlohmann::json;
using Clock = std::chrono::steady_clock;
namespace {
std::mutex output, queueMutex, liveMutex;
std::condition_variable wake;
std::deque<J> commands;
bool ending = false;
std::atomic<bool> stopped{false};
Monero::Wallet* live = nullptr;
void wipe(std::string& value);
void erase(J& value);
void emit(J value) { std::string bytes=value.dump();{std::lock_guard<std::mutex> lock(output);std::cout << bytes << '\n' << std::flush;}wipe(bytes);erase(value); }
struct UserError:std::runtime_error { using std::runtime_error::runtime_error; };
void require(bool ok, const char* message) { if (!ok) throw UserError(message); }
void wipe(std::string& value) { volatile char* p = value.empty() ? nullptr : &value[0]; for (size_t i=0;i<value.size();i++) p[i]=0; }
void erase(J& value) { if(value.is_string()) wipe(value.get_ref<std::string&>()); else if(value.is_object()||value.is_array()) for(auto& child:value)erase(child); }
struct Engine {
 Monero::WalletManager* manager = Monero::WalletManagerFactory::getWalletManager();
 Monero::Wallet* wallet = nullptr;
 Monero::PendingTransaction* quote = nullptr;
 uint64_t quoteId=0, nextQuote=1, target=0;
 Clock::time_point quoted;
 bool connected=false, scanned=false;
 void cancel() { if(quote) wallet->disposeTransaction(quote); quote=nullptr; quoteId=0; }
 void save() { require(wallet->store(""),"Could not save wallet progress. Keep the wallet open and retry."); }
 void close() {
  if(!wallet)return;
  { std::lock_guard<std::mutex> lock(liveMutex); live=nullptr; }
  cancel(); wallet->setListener(nullptr);wallet->stop();
  bool saved=wallet->store(""); manager->closeWallet(wallet,false);wallet=nullptr;
  require(saved,"The wallet closed, but its latest cache could not be saved.");
 }
 ~Engine() { try{close();}catch(...){} }
 void keep(Monero::Wallet* value) {
  require(value!=nullptr,"Could not open this wallet."); wallet=value;
  if(wallet->status()!=Monero::Wallet::Status_Ok){ manager->closeWallet(wallet,false);wallet=nullptr;throw UserError("Could not unlock or restore this wallet. Check its recovery data."); }
  wallet->setAutoRefreshInterval(0);wallet->pauseRefresh();wallet->setRecoveringFromSeed(true);
  std::lock_guard<std::mutex> lock(liveMutex);live=wallet;
 }
 void connect(const J& command) {
  std::string node=command.value("node","");
  require(node.rfind("https://",0)==0,"Choose an HTTPS Monero node.");
  require(wallet->init(node,0,command.value("username",""),command.value("node_password",""),true),"Could not initialize the HTTPS node.");
  wallet->setTrustedDaemon(false);
  require(wallet->connectToDaemon() && wallet->connected()==Monero::Wallet::ConnectionStatus_Connected,"Could not connect securely to the node. Check its address, certificate and login.");
  target=std::max(wallet->daemonBlockChainHeight(),wallet->daemonBlockChainTargetHeight());
  require(target>1,"The node did not report a usable chain height.");connected=true;
 }
 J snapshot(size_t offset=0) {
  J rows=J::array();auto history=wallet->history();history->refresh();
  int count=history->count();
  for(int i=count-1-static_cast<int>(std::min(offset,size_t(count)));i>=0 && rows.size()<200;i--){auto tx=history->transaction(i);
   rows.push_back({{"hash",tx->hash()},{"amount",std::to_string(tx->amount())},{"fee",std::to_string(tx->fee())},{"direction",tx->direction()},{"height",tx->blockHeight()},{"confirmations",tx->confirmations()},{"timestamp",tx->timestamp()},{"pending",tx->isPending()},{"failed",tx->isFailed()}});
  }
  return {{"address",wallet->address(0,0)},{"balance",std::to_string(wallet->balance(0))},{"unlocked",std::to_string(wallet->unlockedBalance(0))},{"height",wallet->blockChainHeight()},{"target",target},{"scanned",scanned},{"max_index",wallet->numSubaddresses(0)-1},{"restore_height",wallet->getRefreshFromBlockHeight()},{"transactions",rows},{"total_transactions",count}};
 }
 J run(const J& c);
};
struct Listener:Monero::WalletListener {
 Engine& e;Clock::time_point start=Clock::now(),last{};bool checkpoint=false;
 explicit Listener(Engine& engine):e(engine){}
 void moneySpent(const std::string&,uint64_t)override{}
 void moneyReceived(const std::string&,uint64_t)override{}
 void unconfirmedMoneyReceived(const std::string&,uint64_t)override{}
 void updated()override{} void refreshed()override{}
 void newBlock(uint64_t height,bool final)override{
  auto now=Clock::now();if(now-start>=std::chrono::seconds(30)){checkpoint=true;e.wallet->stop();}
  if(stopped.load())e.wallet->stop();
  if(final||now-last>=std::chrono::milliseconds(250)){last=now;emit({{"event","progress"},{"height",height},{"target",e.target}});}
 }
};
J Engine::run(const J& c){
 const auto op=c.at("op").get<std::string>();
 if(op=="open"||op=="restore"||op=="create"){
  close();connected=false;scanned=false;target=0;stopped=false;
  int n=c.at("network");require(n>=0&&n<=2,"Invalid Monero network.");auto network=static_cast<Monero::NetworkType>(n);
  std::string path=c.at("path"),password=c.at("password");
  require(op=="open"||(!std::filesystem::exists(path)&&!std::filesystem::exists(path+".keys")),"Existing wallet files were retained. Open that wallet instead of restoring over it.");
  try{
   if(op=="open")keep(manager->openWallet(path,password,network));
   else if(op=="restore"){
    std::string seed=c.at("seed"),passphrase=c.value("passphrase","");uint64_t height=c.at("restore_height");
    Monero::Wallet* restored=nullptr;
    try{restored=c.value("polyseed",false)?manager->createWalletFromPolyseed(path,password,network,seed,passphrase,false,height):manager->recoveryWallet(path,password,seed,network,height,1,passphrase);}catch(...){wipe(seed);wipe(passphrase);throw;}
    wipe(seed);wipe(passphrase);keep(restored);
    if(height>0)wallet->setRefreshFromBlockHeight(height);
   }else if(c.value("legacy",false)){
    keep(manager->createWallet(path,password,"English",network));wallet->setRefreshFromBlockHeight(c.at("restore_height"));
   }else{
    std::string seed,error;require(Monero::Wallet::createPolyseed(seed,error,"English"),"Could not generate recovery words.");
    Monero::Wallet* created=nullptr;try{created=manager->createWalletFromPolyseed(path,password,network,seed,"",true);}catch(...){wipe(seed);throw;}wipe(seed);wipe(error);keep(created);
    connect(c);wallet->setRefreshFromBlockHeight(target>20?target-20:0);
   }
  }catch(...){wipe(password);throw;}wipe(password);
  if(c.contains("expected_address")&&!c.at("expected_address").get<std::string>().empty())require(wallet->address(0,0)==c.at("expected_address").get<std::string>(),"The restored wallet address does not match the paired capsule.");
  auto maximum=c.value("max_index",uint64_t(0));require(maximum<=10000,"Wallet address range is too large.");
  while(wallet->numSubaddresses(0)<=maximum)wallet->addSubaddress(0,"");
  save();return snapshot();
 }
 require(wallet!=nullptr,"Unlock a wallet first.");
 if(op=="close"){close();return J::object();}
 if(op=="cancel"){if(c.at("quote")==quoteId)cancel();return J::object();}
 if(op=="connect"){require(!quote,"Finish the current payment review first.");connected=false;scanned=false;connect(c);return snapshot();}
 if(op=="snapshot")return snapshot(c.value("offset",size_t(0)));
 if(op=="scan"){
  require(!quote,"Finish the current payment review first.");require(connected,"Connect to your node first.");
  Listener listener(*this);wallet->setListener(&listener);bool success=false;
  try{success=c.value("rescan",false)?wallet->rescanBlockchain():wallet->refresh();}catch(...){wallet->setListener(nullptr);save();throw;}
  wallet->setListener(nullptr);save();
  scanned=success&&!stopped&&!listener.checkpoint&&wallet->synchronized();
  if(!success&&!stopped&&!listener.checkpoint)throw UserError("The scan was interrupted. Saved progress can be resumed.");
  auto value=snapshot();value["stopped"]=stopped.load();value["checkpoint"]=listener.checkpoint;value["rescan_started"]=c.value("rescan",false);return value;
 }
 if(op=="receive"){
  require(!quote,"Finish the current payment review first.");wallet->addSubaddress(0,c.value("label","Monogram request"));save();
  return {{"address",wallet->address(0,wallet->numSubaddresses(0)-1)},{"max_index",wallet->numSubaddresses(0)-1}};
 }
 if(op=="seed"){
  std::string seed,offset;bool poly=wallet->getPolyseed(seed,offset);wipe(offset);if(!poly){wipe(seed);seed=wallet->seed();}
  require(!seed.empty(),"This wallet has no recoverable seed.");J result={{"seed",seed},{"polyseed",poly}};wipe(seed);return result;
 }
 if(op=="prepare"||op=="sweep"){
  require(scanned&&connected&&wallet->synchronized(),"Finish scanning this wallet before sending.");require(!quote,"Finish or cancel the current payment review first.");
  std::string destination=c.at("destination");require(Monero::Wallet::addressValid(destination,wallet->nettype()),"The destination is not valid for this Monero network.");
  std::string amount=op=="sweep"?"1":c.at("amount").get<std::string>();require(!amount.empty()&&amount.size()<=20&&amount.find_first_not_of("0123456789")==std::string::npos,"Invalid atomic amount.");
  size_t end=0;uint64_t atomic=std::stoull(amount,&end);require(end==amount.size()&&atomic>0,"Enter a positive XMR amount.");
  auto tx=wallet->createTransaction(destination,"",(op=="sweep"?Monero::optional<uint64_t>():Monero::optional<uint64_t>(atomic)),0,Monero::PendingTransaction::Priority_Default,0);
  require(tx!=nullptr,"Could not prepare this payment.");
  if(tx->status()!=Monero::PendingTransaction::Status_Ok||(op!="sweep"&&tx->amount()!=atomic)||tx->amount()==0||tx->txCount()>128||tx->fee()>UINT64_MAX-tx->amount()||tx->amount()+tx->fee()>wallet->unlockedBalance(0)){wallet->disposeTransaction(tx);throw UserError("Could not prepare the exact payment with available unlocked funds.");}
  atomic=tx->amount();quote=tx;quoteId=nextQuote++;quoted=Clock::now();return {{"quote",quoteId},{"destination",destination},{"amount",std::to_string(atomic)},{"fee",std::to_string(tx->fee())},{"hashes",tx->txid()},{"tx_count",tx->txCount()}};
 }
 if(op=="commit"){
  if(!quote||quoteId!=c.at("quote").get<uint64_t>())return {{"status","not_sent"},{"reason","invalid_review"}};
  if(Clock::now()-quoted>std::chrono::minutes(3)){cancel();return {{"status","not_sent"},{"reason","expired_review"}};}
  auto tx=quote;quote=nullptr;quoteId=0;auto hashes=tx->txid();bool sent=false;
  try{sent=tx->commit();}catch(...){}wallet->disposeTransaction(tx);
  bool saved=false;try{saved=wallet->store("");}catch(...){}
  return {{"status",sent?"broadcast":"unknown"},{"hashes",hashes},{"cache_saved",saved}};
 }
 throw UserError("Unsupported wallet operation.");
}
}
int main(){
 tools::set_max_concurrency(2); // Leave CPU time for the chat UI while scanning.
 umask(0077);struct rlimit limit{0,0};setrlimit(RLIMIT_CORE,&limit);std::signal(SIGPIPE,SIG_IGN);
 Monero::Wallet::init("monogram-wallet-helper","","/dev/null",false);
 std::thread actor([]{Engine e;for(;;){J c;{std::unique_lock<std::mutex> lock(queueMutex);wake.wait(lock,[]{return ending||!commands.empty();});if(commands.empty())break;c=std::move(commands.front());commands.pop_front();}
  uint64_t id=c.value("id",uint64_t(0));try{J result=e.run(c);emit({{"id",id},{"result",result}});erase(result);}catch(const UserError& error){emit({{"id",id},{"error",error.what()}});}catch(...){emit({{"id",id},{"error","Wallet operation failed. Your saved wallet files were retained."}});}erase(c);
 }});
 for(;;){std::string line;char ch;while(std::cin.get(ch)&&ch!='\n'){line+=ch;if(line.size()>32768)break;}if(!std::cin||line.size()>32768){wipe(line);break;}
  try{J c=J::parse(line);wipe(line);if(c.value("op","")=="stop"){stopped=true;std::lock_guard<std::mutex> lock(liveMutex);if(live)live->stop();}else{std::lock_guard<std::mutex> lock(queueMutex);if(commands.size()>=4){erase(c);break;}if(c.value("op","")=="scan")stopped=false;commands.push_back(std::move(c));wake.notify_one();}}catch(...){wipe(line);break;}
 }
 {std::lock_guard<std::mutex> lock(queueMutex);ending=true;for(auto& c:commands)erase(c);commands.clear();}stopped=true;{std::lock_guard<std::mutex> lock(liveMutex);if(live)live->stop();}wake.notify_one();actor.join();
}
