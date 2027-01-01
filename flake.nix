{
  description = "Touchpad Toolkit — spatial touchpad gestures, zones, and HUD overlays for Linux/X11";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs { inherit system; }));
      libs =
        pkgs:
        with pkgs;
        [
          libGL # libglvnd dispatch: EGL, GLESv2, GL + headers (dev output)
          # Mesa/GPU driver comes from the host at /run/opengl-driver
          libx11
          libxext # XShape (click-through HUD input shape)
          libxrandr # primary-monitor geometry
          libxfixes
          libxcb
          xorgproto
        ];
      testTools =
        pkgs:
        with pkgs;
        [
          xvfb
          xwininfo
          xprop
          xrandr
          xdpyinfo
          xdotool
          wmctrl
          xwd
          dbus
        ];
    in
    {
      devShells = forAllSystems (
        pkgs:
        {
          default = pkgs.mkShell {
            name = "touchpad-toolkit";

            packages = with pkgs; [
              # Rust toolchain (nixpkgs-unstable pinned in flake.lock; currently 1.99.1)
              rustc
              cargo
              rustfmt
              clippy

              # Native build tools
              gcc
              binutils
              gnumake
              pkg-config
              gitMinimal

              # Read-only evdev debugging helper for a real touchpad.
              evtest

              # Private-Xvfb / fake-tray / HUD test tools
            ] ++ testTools pkgs;

            buildInputs = libs pkgs;

            env = {
              LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (libs pkgs);
              RUST_BACKTRACE = "1";
            };

            shellHook = ''
              echo "touchpad-toolkit dev shell"
              echo "  rustc:   $(rustc --version)"
              echo "  cargo:   $(cargo --version)"
              echo "  xdotool: $(xdotool --version 2>/dev/null | head -n 1 || true)"
              echo "  wmctrl:  $(wmctrl --version 2>/dev/null | head -n 1 || true)"
              echo "  Xvfb, evtest, xwininfo/xprop/xwd ready; EGL/GLES3/X11 headers ready"
              echo "  Real touchpad/uinput nodes are host-provided (/dev/input, /dev/uinput);"
              echo "  Mesa driver via host /run/opengl-driver"
              echo "  cargo test | cargo build --release"
            '';
          };
        }
      );
    };
}
