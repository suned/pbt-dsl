{
  # Installs the `pbt` command with its VM driver and guest, on macOS and Linux (ADR 0080). Development
  # still goes through devbox (ADR 0005); this flake only builds what a user of `pbt` needs.
  description = "pbt: property-based testing of services from specifications";

  inputs = {
    # The revision devbox.lock resolves Firecracker 1.18.0 from.
    nixpkgs.url = "github:NixOS/nixpkgs/d9479961b0aad699cf4ab2f6b5b4d8751dabeaea";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      # Nixpkgs no longer builds for Intel Macs.
      systems = [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      }));
    in
    {
      packages = forAll (pkgs:
        let
          inherit (pkgs) lib stdenv;
          # The toolchain rust-toolchain.toml pins (ADR 0009), with the guest's musl targets.
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          rustPlatform = pkgs.makeRustPlatform { cargo = toolchain; rustc = toolchain; };
          version = (lib.importTOML ./Cargo.toml).workspace.package.version;

          source = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./rust-toolchain.toml
              ./crates
              ./guest/Cargo.toml
              ./guest/Cargo.lock
              ./guest/.cargo
              ./guest/agent
              ./guest/mkinitrd.py
            ];
          };

          arch = stdenv.hostPlatform.parsed.cpu.name;

          # Kata Containers' guest kernel, as guest/build.sh fetches it; the hashes are the kernel's own.
          kataVersion = "4.3.1";
          kernelName = "vmlinux-6.18.56-208";
          kernel = stdenv.mkDerivation {
            name = kernelName;
            nativeBuildInputs = [ pkgs.curl pkgs.zstd pkgs.gnutar ];
            SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
            dontUnpack = true;
            buildPhase = ''
              curl -fsSL "https://github.com/kata-containers/kata-containers/releases/download/${kataVersion}/kata-static-${kataVersion}-${{ aarch64 = "arm64"; x86_64 = "amd64"; }.${arch}}.tar.zst" \
                | zstd -dc \
                | tar -xOf - "./opt/kata/share/kata-containers/${kernelName}" > $out
            '';
            dontInstall = true;
            dontFixup = true;
            outputHashMode = "flat";
            outputHashAlgo = "sha256";
            outputHash = {
              aarch64 = "dece388830720fe8bddb41552fff5f486240aeece5acc0aebc1812761e3e3f66";
              x86_64 = "f87d8359035cb7557b16a319e6431ea09b183e62268aef436bf8dc6530d786b6";
            }.${arch};
          };

          # The guest kernel, initrd and writable disk, laid out as guest/build.sh lays out guest/out/, but
          # without the virtualization probes and their files, which only the probe tests use.
          guest = stdenv.mkDerivation {
            pname = "pbt-guest";
            inherit version;
            src = source;
            cargoRoot = "guest";
            cargoDeps = rustPlatform.importCargoLock { lockFile = ./guest/Cargo.lock; };
            nativeBuildInputs = [ toolchain rustPlatform.cargoSetupHook pkgs.python3 pkgs.e2fsprogs ];
            buildPhase = ''
              runHook preBuild
              (cd guest && cargo build --release --offline --target ${arch}-unknown-linux-musl)
              staging="$TMPDIR/staging"
              mkdir -p "$staging"/{proc,sys,dev,run,tmp,work,work-base}
              cp guest/target/${arch}-unknown-linux-musl/release/pbt-agent "$staging/init"
              python3 guest/mkinitrd.py "$staging" initrd.cpio.gz
              mke2fs -q -F -t ext4 -O ^has_journal -N 16384 -E lazy_itable_init=0 -L pbt-upper upper.ext4 1G
              runHook postBuild
            '';
            installPhase = ''
              mkdir -p $out
              cp ${kernel} $out/Image
              cp initrd.cpio.gz $out/
              cp --sparse=always upper.ext4 $out/
            '';
            dontFixup = true;
          };

          # The `pbt` command and the VM driver, which on macOS must carry the virtualization entitlement.
          unwrapped = rustPlatform.buildRustPackage {
            pname = "pbt-unwrapped";
            inherit version;
            src = source;
            cargoLock.lockFile = ./Cargo.lock;
            cargoBuildFlags = [ "-p" "pbt" "-p" "pbt-vmm" ];
            # The tests start services and VMs; `devbox run test-pbt` runs them.
            doCheck = false;
            nativeBuildInputs = lib.optional stdenv.hostPlatform.isDarwin pkgs.rcodesign;
            postFixup = lib.optionalString stdenv.hostPlatform.isDarwin ''
              rcodesign sign --entitlements-xml-path crates/pbt-vmm/vmm.entitlements $out/bin/pbt-vmm
            '';
          };
        in
        {
          inherit guest;
          pbt-unwrapped = unwrapped;
          pbt = pkgs.runCommand "pbt-${version}"
            {
              nativeBuildInputs = [ pkgs.makeWrapper ];
              meta.mainProgram = "pbt";
            }
            ''
              mkdir -p $out/bin $out/libexec/pbt
              ln -s ${unwrapped}/bin/pbt-vmm $out/libexec/pbt/pbt-vmm
              ln -s ${guest} $out/libexec/pbt/guest
              makeWrapper ${unwrapped}/bin/pbt $out/bin/pbt \
                --set-default PBT_VMM $out/libexec/pbt/pbt-vmm \
                --set-default PBT_GUEST $out/libexec/pbt/guest \
                --prefix PATH : ${lib.makeBinPath ([ pkgs.crane pkgs.erofs-utils ]
                  ++ lib.optional stdenv.hostPlatform.isLinux pkgs.firecracker)}
            '';
          default = self.packages.${pkgs.stdenv.hostPlatform.system}.pbt;
        });

      apps = forAll (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.pbt}/bin/pbt";
        };
      });
    };
}
