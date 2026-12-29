# Installation

## 1. System requirements and dependencies

to build and run the compositor, the following are required:

- **for building:** Rust (`rustc` + `cargo`, edition 2021) and `pkg-config`.
- **system libraries (build & runtime):**
  - `wayland`, `libxkbcommon`
  - `libglvnd`, `mesa` (EGL / GLES), `libgbm`
  - `udev` (`libudev`), `libinput`, `seatd` (`libseat`)
  - `libX11`, `libXcursor`, `libXi`, `libXrandr` (for the `winit` backend and XWayland)
- **runtime utilities:**
  - **required:** `xwayland` (for X11 applications, see [src/main.rs](../../src/main.rs)), `fontconfig` (`fc-match`) and any sans-serif font (or the `HORIZON_FONT_PATH` environment variable, see [src/notifications.rs](../../src/notifications.rs)).
  - **for a tty session:** a running `systemd-logind` or `seatd`.
  - **optional (for built-in features and default binds):** `wl-clipboard` (`wl-copy` for screenshots), `cava` (audio visualizer in [src/visualizer.rs](../../src/visualizer.rs)), `foot` (terminal) and gpu-screen-recorder (for screen recording).

> [!IMPORTANT]
> when building, you must build the **entire workspace**, not just the root crate. the shell panels are extracted into the dynamic library `libhorizon_shell.so` ([crates/horizon-shell/Cargo.toml](../../crates/horizon-shell/Cargo.toml)). according to `ShellReloader::find_latest_so` in [src/state.rs](../../src/state.rs), the compiled binary looks for `libhorizon_shell.so` **next to itself** (in the same directory), so both files must be copied during installation.

---

## 2. Installing dependencies on classic distributions

### Arch Linux / Manjaro / EndeavourOS
```bash
sudo pacman -S --needed \
  rust pkgconf wayland libxkbcommon mesa libglvnd libinput seatd systemd-libs \
  libx11 libxcursor libxi libxrandr xorg-xwayland fontconfig ttf-dejavu \
  wl-clipboard cava foot rofi
```

### Ubuntu / Debian
> [!NOTE]
> on older Debian/Ubuntu releases, the `rustc` package from `apt` may be too old for `smithay = 0.7.1`. in that case, install Rust via `rustup`: (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`) instead of `apt`.

```bash
sudo apt update
sudo apt install -y \
  pkg-config libwayland-dev libxkbcommon-dev libegl-dev libgles-dev libgbm-dev \
  libudev-dev libinput-dev libseat-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev \
  xwayland fontconfig fonts-dejavu-core wl-clipboard cava foot rofi
```

### Fedora
```bash
sudo dnf install -y \
  rust cargo pkgconf-pkg-config wayland-devel libxkbcommon-devel \
  mesa-libEGL-devel mesa-libGLES-devel mesa-libgbm-devel systemd-devel \
  libinput-devel libseat-devel libX11-devel libXcursor-devel libXi-devel libXrandr-devel \
  xorg-x11-server-Xwayland fontconfig dejavu-sans-fonts wl-clipboard cava foot rofi
```

### openSUSE Tumbleweed
```bash
sudo zypper install -y \
  rust cargo pkg-config wayland-devel libxkbcommon-devel \
  Mesa-libEGL-devel Mesa-libGLESv2-devel libgbm-devel systemd-devel \
  libinput-devel libseat-devel libX11-devel libXcursor-devel libXi-devel libXrandr-devel \
  xwayland fontconfig dejavu-fonts wl-clipboard cava foot rofi
```

---

## 3. building and installation (for all distributions, except NixOS)

1. clone the repository and build the workspace in release mode:
   ```bash
   git clone https://github.com/d1mazaurus7/horizon-wm.git
   cd horizon-wm
   cargo build --release --workspace
   ```

2. install the binary and `libhorizon_shell.so` into the same directory:
   - **locally for the current user (`~/.local/bin`):**
     ```bash
     install -Dm755 target/release/horizon-wm ~/.local/bin/horizon-wm
     install -Dm755 target/release/libhorizon_shell.so ~/.local/bin/libhorizon_shell.so
     ```
     make sure `~/.local/bin` is added to `PATH`.

   - **system-wide (`/usr/local/bin`):**
     ```bash
     sudo install -Dm755 target/release/horizon-wm /usr/local/bin/horizon-wm
     sudo install -Dm755 target/release/libhorizon_shell.so /usr/local/bin/libhorizon_shell.so
     ```

3. *(optional)* add a `.desktop` file for a Display Manager (GDM, SDDM, greetd, etc.):
   ```bash
   sudo tee /usr/share/wayland-sessions/horizon-wm.desktop >/dev/null <<'EOF'
   [Desktop Entry]
   Name=Horizon-WM
   Comment=Experimental hybrid Wayland compositor
   Exec=horizon-wm --tty
   Type=Application
   DesktopNames=horizon-wm
   EOF
   ```

4. **permissions for TTY (if using `seatd` instead of `systemd-logind`):**
   ```bash
   sudo systemctl enable --now seatd
   sudo usermod -aG seat,video,input "$USER"
   ```
   after this, reboot

---

## 4. Installing on NixOS

the repo already has [flake.nix](../../flake.nix) with a ready-to-use `devShell`. On NixOS there are two main scenarios: local building via `nix develop` and a full package in the flake for declarative installation.

### option 1: quick build via the existing `flake.nix`

you can build the compositor inside `devShell`:
```bash
git clone https://github.com/d1mazaurus7/horizon-wm.git
cd horizon-wm
nix develop --command cargo build --release --workspace
```

since on NixOS dynamic libraries are not located in `/usr/lib`, to run a binary built outside the Nix store you need to pass `LD_LIBRARY_PATH` and `HORIZON_FONT_PATH`. the easiest way is to create a wrapper script in `~/.local/bin/horizon-wm`:
```bash
mkdir -p ~/.local/bin
cat > ~/.local/bin/horizon-wm <<'EOF'
#!/usr/bin/env bash
exec nix develop /path/to/horizon-wm --command /path/to/horizon-wm/target/release/horizon-wm "$@"
EOF
chmod +x ~/.local/bin/horizon-wm
```
*(replace `/path/to/horizon-wm` with the actual path to the cloned repository; if you followed the guide, it will be: ~/horizon-wm/)*

---

### option 2: declarative installation via flake

to install `horizon-wm` as a regular NixOS package (in `environment.systemPackages` or `sessionPackages`), add `packages` to the `outputs` of [flake.nix](../../flake.nix) (provided there is an up-to-date `Cargo.lock` in the root of the repository):

```nix
      packages = forAllSystems (pkgs:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            libglvnd
            libgbm
            mesa
            udev
            libinput
            seatd
            libx11
            libxcursor
            libxi
            libxrandr
          ];
          runtimeBins = with pkgs; [
            xwayland
            wl-clipboard
            fontconfig
            # optional: cava foot rofi
          ];
        in
        {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = "horizon-wm";
            version = "0.1.0";
            src = ./.;

            cargoLock = {
              lockFile = ./Cargo.lock;
            };

            nativeBuildInputs = with pkgs; [
              pkg-config
              makeWrapper
            ];

            buildInputs = runtimeLibs;
            cargoBuildFlags = [ "--workspace" ];

            postInstall = ''
              find target -name 'libhorizon_shell.so' -exec install -Dm755 {} "$out/bin/libhorizon_shell.so" \;

              wrapProgram "$out/bin/horizon-wm" \
                --prefix PATH : "${pkgs.lib.makeBinPath runtimeBins}" \
                --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}" \
                --set-default HORIZON_FONT_PATH "${pkgs.dejavu_fonts}/share/fonts/truetype/DejaVuSans.ttf"

              mkdir -p "$out/share/wayland-sessions"
              cat > "$out/share/wayland-sessions/horizon-wm.desktop" <<EOF
              [Desktop Entry]
              Name=Horizon-WM
              Comment=Experimental hybrid Wayland compositor
              Exec=$out/bin/horizon-wm --tty
              Type=Application
              DesktopNames=horizon-wm
              EOF
            '';

            passthru.providedSessions = [ "horizon-wm" ];
          };
        });
```

#### connecting in `configuration.nix` (NixOS Flakes)

1. add the input to your system's `flake.nix`:
   ```nix
   inputs = {
     nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
     horizon-wm.url = "github:d1mazaurus7/horizon-wm";
   };
   ```

2. In `configuration.nix`, enable graphics, `seatd` (if needed in addition to `systemd-logind`), and add the package:
   ```nix
   { pkgs, inputs, ... }:
   let
     horizonPkg = inputs.horizon-wm.packages.${pkgs.system}.default;
   in
   {
     hardware.graphics.enable = true;
     services.seatd.enable = true; # optional, if you do not use only logind

     environment.systemPackages = [ horizonPkg ];

     # If you use a Display Manager (GDM / SDDM / LightDM):
     services.displayManager.sessionPackages = [ horizonPkg ];
   }
   ```
   if you use `greetd` (for example, `tuigreet`), it is enough to specify the launch command `horizon-wm --tty`.

---

## 5. Launch verification

- **inside an already running Wayland/X11 session (in a `winit` window):**
  ```bash
  horizon-wm --winit
  ```
- **directly from TTY (DRM/KMS):**
  ```bash
  horizon-wm --tty
  ```
  (Without flags, the mode is detected automatically: if `WAYLAND_DISPLAY` or `DISPLAY` is present, `winit` is launched, otherwise `tty`.)
- On crash, the compositor writes a stacktrace to `/tmp/horizon-crash.log` ([src/main.rs](../../src/main.rs)).
