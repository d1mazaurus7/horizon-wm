# Установка

## 1. Системные требования и зависимости

для сборки и работы композитора требуются:

- **для сборки:** Rust (`rustc` + `cargo`, edition 2021) и `pkg-config`.
- **системные библиотеки (build & runtime):**
  - `wayland`, `libxkbcommon`
  - `libglvnd`, `mesa` (EGL / GLES), `libgbm`
  - `udev` (`libudev`), `libinput`, `seatd` (`libseat`)
  - `libX11`, `libXcursor`, `libXi`, `libXrandr` (для `winit`-бэкенда и XWayland)
- **runtime-утилиты:**
  - **обязательно:** `xwayland` (для X11-приложений, см. [src/main.rs](../../src/main.rs)), `fontconfig` (`fc-match`) и любой sans-serif шрифт (либо переменная окружения `HORIZON_FONT_PATH`, см. [src/notifications.rs](../../src/notifications.rs)).
  - **для tty-сессии:** работающий `systemd-logind` или `seatd`.
  - **опционально (для встроенных функций и дефолтных биндов):** `wl-clipboard` (`wl-copy` для скриншотов), `cava` (аудио-визуализатор в [src/visualizer.rs](../../src/visualizer.rs)), `foot` (терминал) и gpu-screen-recorder (для записи экрана).

> [!IMPORTANT]
> при сборке обязательно нужно собирать **весь workspace**, а не только корневой крейт. шелл-панели вынесены в динамическую библиотеку `libhorizon_shell.so` ([crates/horizon-shell/Cargo.toml](../../crates/horizon-shell/Cargo.toml)). согласно `ShellReloader::find_latest_so` в [src/state.rs](../../src/state.rs), скомпилированный бинарник ищет `libhorizon_shell.so` **рядом с собой** (в той же директории), поэтому при установке нужно копировать оба файла.

---

## 2. Установка зависимостей на классических дистрибутивах

### Arch Linux / Manjaro / EndeavourOS
```bash
sudo pacman -S --needed \
  rust pkgconf wayland libxkbcommon mesa libglvnd libinput seatd systemd-libs \
  libx11 libxcursor libxi libxrandr xorg-xwayland fontconfig ttf-dejavu \
  wl-clipboard cava foot rofi
```

### Ubuntu / Debian
> [!NOTE]
> в старых выпусках Debian/Ubuntu пакет `rustc` из `apt` может быть слишком старым для `smithay = 0.7.1`. в таком случае установи Rust через `rustup`: (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`) вместо `apt`.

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

## 3. cборка и установка (для всех дистрибутивов, но кроме NixOS)

1. склонируй репозиторий и собери workspace в release-режиме:
   ```bash
   git clone https://github.com/d1mazaurus7/horizon-wm.git
   cd horizon-wm
   cargo build --release --workspace
   ```

2. установи бинарник и `libhorizon_shell.so` в одну директорию:
   - **локально для текущего пользователя (`~/.local/bin`):**
     ```bash
     install -Dm755 target/release/horizon-wm ~/.local/bin/horizon-wm
     install -Dm755 target/release/libhorizon_shell.so ~/.local/bin/libhorizon_shell.so
     ```
     убедись, что `~/.local/bin` добавлен в `PATH`.

   - **системно (`/usr/local/bin`):**
     ```bash
     sudo install -Dm755 target/release/horizon-wm /usr/local/bin/horizon-wm
     sudo install -Dm755 target/release/libhorizon_shell.so /usr/local/bin/libhorizon_shell.so
     ```

3. *(по желанию)* добавь `.desktop`-файл для Display Manager (GDM, SDDM, greetd и тд):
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

4. **права для TTY (если используешь `seatd` вместо `systemd-logind`):**
   ```bash
   sudo systemctl enable --now seatd
   sudo usermod -aG seat,video,input "$USER"
   ```
   после этого перезагрузись

---

## 4. Установка на NixOS

в репо уже есть [flake.nix](../../flake.nix) с готовым `devShell`. На NixOS есть два основных сценария: локальная сборка через `nix develop` и полноценный пакет в flake для декларативной установки.

### вариант 1: быстрая сборка через существующий `flake.nix`

можно собрать композитор внутри `devShell`:
```bash
git clone https://github.com/d1mazaurus7/horizon-wm.git
cd horizon-wm
nix develop --command cargo build --release --workspace
```

тк на NixOS динамические библиотеки не лежат в `/usr/lib`, для запуска собранного вне Nix-стора бинарника нужно пробросить `LD_LIBRARY_PATH` и `HORIZON_FONT_PATH`. удобнее всего сделать wrapper-скрипт в `~/.local/bin/horizon-wm`:
```bash
mkdir -p ~/.local/bin
cat > ~/.local/bin/horizon-wm <<'EOF'
#!/usr/bin/env bash
exec nix develop /path/to/horizon-wm --command /path/to/horizon-wm/target/release/horizon-wm "$@"
EOF
chmod +x ~/.local/bin/horizon-wm
```
*(замени `/path/to/horizon-wm` на реальный путь к клону репозитория, если ты делал все по гайду это будет: ~/horizon-wm/)*

---

### вариант 2: декларативная установка через flake

чтобы устанавливать `horizon-wm` как обычный пакет NixOS (в `environment.systemPackages` или `sessionPackages`), добавьте `packages` в `outputs` файла [flake.nix](../../flake.nix) (при условии, что в корне репозитория есть актуальный `Cargo.lock`):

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
            # опционально: cava foot rofi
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

#### подключение в `configuration.nix` (NixOS Flakes)

1. добавь вход в `flake.nix` системы:
   ```nix
   inputs = {
     nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
     horizon-wm.url = "github:d1mazaurus7/horizon-wm";
   };
   ```

2. В `configuration.nix` включи графику, `seatd` (если нужен помимо `systemd-logind`) и добавь пакет:
   ```nix
   { pkgs, inputs, ... }:
   let
     horizonPkg = inputs.horizon-wm.packages.${pkgs.system}.default;
   in
   {
     hardware.graphics.enable = true;
     services.seatd.enable = true; # опционально, если не используете только logind

     environment.systemPackages = [ horizonPkg ];

     # Если используете Display Manager (GDM / SDDM / LightDM):
     services.displayManager.sessionPackages = [ horizonPkg ];
   }
   ``` 
   eсли используешь `greetd` (например, `tuigreet`), достаточно указать команду запуска `horizon-wm --tty`.

---

## 5. Проверка запуска

- **внутри уже запущенного Wayland/X11 сеанса (в окне `winit`):**
  ```bash
  horizon-wm --winit
  ```
- **напрямую из TTY (DRM/KMS):**
  ```bash
  horizon-wm --tty
  ```
  (Без флагов режим определяется автоматически: при наличии `WAYLAND_DISPLAY` или `DISPLAY` запускается `winit`, иначе `tty`.)
- При падении композитор пишет стектрейс в `/tmp/horizon-crash.log` ([src/main.rs](../../src/main.rs)).
