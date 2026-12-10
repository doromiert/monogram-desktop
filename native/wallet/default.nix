{ pkgs }:
let
  lock = builtins.fromJSON (builtins.readFile ./lock.json);
  source = pkgs.fetchurl lock.monero;
  polyseed = pkgs.fetchurl lock.polyseed;
  utf8proc = pkgs.fetchurl lock.utf8proc;
  sdk = (pkgs.monero-cli.override { trezorSupport = false; }).overrideAttrs (old: {
  pname = "monogram-wallet-sdk";
  version = "0.9.7-9c2e01c";
  src = source;
  patches = [];
  nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.python3 ];
  buildInputs = old.buildInputs ++ [ pkgs.nlohmann_json ];
  postPatch = old.postPatch + ''
    substituteInPlace external/CMakeLists.txt --replace-fail \
      'add_subdirectory(randomx EXCLUDE_FROM_ALL)' \
      'find_library(RANDOMX_LIBRARY randomx)
    find_package(RapidJSON)' 
    tar -xf ${polyseed} --strip-components=1 -C external/polyseed
    tar -xf ${utf8proc} --strip-components=1 -C external/utf8proc
    # The mobile API silently ignores use_ssl and uses permissive autodetection.
    # This helper exclusively uses HTTPS: require both TLS and system CA/hostname validation.
    substituteInPlace src/wallet/api/wallet.cpp --replace-fail \
      'm_wallet->init(daemon_address, m_daemon_login, proxy_address, upper_transaction_size_limit)' \
      'm_wallet->init(daemon_address, m_daemon_login, proxy_address, upper_transaction_size_limit, false, epee::net_utils::ssl_options_t(epee::net_utils::ssl_support_t::e_ssl_support_enabled))'
    cp ${pkgs.writeText "wallet-link-stub.cpp" "int main(){}"} src/wallet/api/monogram_helper.cpp
    cat ${./helper.cmake} >> src/wallet/api/CMakeLists.txt
  '';
  cmakeFlags = old.cmakeFlags ++ [ "-DCMAKE_POLICY_VERSION_MINIMUM=3.5" "-DBUILD_TESTS=OFF" "-DSTACK_TRACE=OFF" ];
  buildFlags = [ "wallet_api" ];
  doCheck = false;
  installPhase = ''
    mkdir -p $out/lib $out/include
    find . \( -name '*.a' -o -name '*.so*' \) -exec cp -a -t $out/lib {} +
    cp ../src/wallet/api/wallet2_api.h $out/include/
    python3 ${./link-flags.py} src/wallet/api/CMakeFiles/monogram-wallet-helper.dir/link.txt $out
    install -Dm644 ../LICENSE $out/share/licenses/monero/LICENSE
  '';
  meta = old.meta // { mainProgram = "monogram-wallet-helper"; };
});
in pkgs.stdenv.mkDerivation {
  pname = "monogram-wallet-helper";
  version = "0.9.7-9c2e01c";
  passthru = { inherit sdk; };
  dontUnpack = true;
  nativeBuildInputs = [ pkgs.makeWrapper ];
  buildInputs = [ pkgs.nlohmann_json pkgs.randomx ];
  buildPhase = ''
    mkdir -p CMakeFiles/monogram-wallet-helper.dir
    $CXX -std=c++17 -O2 -pthread -I${sdk}/include ${./helper.cpp} @${sdk}/link-flags.txt -o monogram-wallet-helper
  '';
  installPhase = ''
    install -Dm755 monogram-wallet-helper $out/bin/monogram-wallet-helper
    mkdir -p $out/share/licenses/monogram-wallet-helper
    cp ${./licenses}/* $out/share/licenses/monogram-wallet-helper/
    wrapProgram $out/bin/monogram-wallet-helper --set SSL_CERT_FILE ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
  '';
  doCheck = false;
}
