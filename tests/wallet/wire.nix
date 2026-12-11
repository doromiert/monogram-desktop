let
 c=builtins.getFlake "github:zenos-n/zenpkgs/1b05d16b931878c897298e9863055a5e2bf7f5bb";
 p=import c.inputs.nixpkgs {system="x86_64-linux";};
in (p.callPackage ../../default.nix {}).overrideAttrs(old:{
 pname="monogram-wallet-wire-check";
 MONOGRAM_WALLET_HELPER="/unused";
 buildPhase=''
  deps=target/${p.stdenv.hostPlatform.rust.rustcTarget}/release/deps
  [ -d "$deps" ] || deps=target/release/deps
  arguments=()
  for name in base64 zeroize openssl tiny_keccak curve25519_dalek percent_encoding; do
    library=$(find "$deps" -maxdepth 1 -name "lib$name-*.rlib" | head -n 1)
    test -n "$library"
    arguments+=(--extern "$name=$library")
  done
  rustc -C lto=thin --edition 2024 --test tests/wallet_protocol.rs -L "dependency=$deps" -L dependency=target/release/deps "''${arguments[@]}" -o wallet-wire-check
  ./wallet-wire-check | tee wallet-check.log
 '';
 installPhase="mkdir -p $out; cp wallet-check.log $out/";
 doCheck=false;
 dontFixup=true;
})
