#!/bin/bash
# 在 Mac 上安装或升级 AyanamiTaskManager：
#
#   curl -fsSL https://github.com/ayanamislover/AyanamiTaskManager/releases/latest/download/install-mac.sh | bash
#
#   --uninstall     卸载，数据留着（经 curl 用时写成 `| bash -s -- --uninstall`）
#   --file <包>     装本地的安装包，旁边要有同名的 .sha256
#
# 只用系统自带的 bash 3.2 与命令，不要 sudo。全部放在函数里：下载断在半路时什么都不会执行。
set -euo pipefail

# 打包时填上（scripts/package-mac.ts）。
VERSION=""
RELEASES="https://github.com/ayanamislover/AyanamiTaskManager/releases/download"
NAME="AyanamiTaskManager"
LABEL="com.ayanamislover.atm"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"
SUPPORT="$HOME/Library/Application Support"
STAGE=""

fail() {
  echo "$*" >&2
  exit 1
}

cleanup() {
  [ -z "$STAGE" ] || rm -rf "$STAGE"
}

installed_app() {
  local folder
  for folder in /Applications "$HOME/Applications"; do
    if [ -d "$folder/$NAME.app" ]; then
      echo "$folder/$NAME.app"
      return
    fi
  done
}

check_mac() {
  [ "$(id -u)" != 0 ] || fail "不要用 sudo 运行：ATM 装在你自己的账户里。"
  [ "$(uname -s)" = Darwin ] || fail "这个脚本只用于 Mac；Windows 请到发布页下载安装程序。"
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] ||
    fail "ATM 只支持 Apple 芯片（M 系列）的 Mac。"
  local version
  version="$(sw_vers -productVersion)"
  [ "${version%%.*}" -ge 13 ] || fail "ATM 需要 macOS 13 或更新的版本，这台是 ${version}。"
}

running() {
  pgrep -U "$(id -u)" -f "^$1/Contents/MacOS/$NAME" >/dev/null
}

# 正常退出，等它把数据写完；不强杀。
stop_app() {
  local waited=0
  launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true
  while running "$1"; do
    [ "$waited" -gt 0 ] || pkill -TERM -U "$(id -u)" -f "^$1/Contents/MacOS/$NAME" || true
    [ "$waited" -lt 30 ] || fail "ATM 还没退出。请从菜单栏的 ATM 图标退出它，再运行一次。"
    sleep 1
    waited=$((waited + 1))
  done
}

# 取到安装包并核对校验和，路径放进 PACKAGE。
fetch() {
  if [ -n "$PACKAGE" ]; then
    [ -f "$PACKAGE" ] || fail "找不到 $PACKAGE"
    [ -f "$PACKAGE.sha256" ] || fail "找不到 $PACKAGE.sha256"
  else
    [ -n "$VERSION" ] || fail "请用发布页里的 install-mac.sh，或用 --file 指定安装包。"
    local file="atm-$VERSION-macos-arm64.tar.gz"
    echo "正在下载 ATM $VERSION"
    curl -fL --progress-bar -o "$STAGE/$file" "$RELEASES/v$VERSION/$file" ||
      fail "下载失败，请检查网络后再试。"
    curl -fsSL -o "$STAGE/$file.sha256" "$RELEASES/v$VERSION/$file.sha256" ||
      fail "下载失败，请检查网络后再试。"
    PACKAGE="$STAGE/$file"
  fi
  local expected actual
  expected="$(cut -d ' ' -f 1 "$PACKAGE.sha256")"
  actual="$(shasum -a 256 "$PACKAGE" | cut -d ' ' -f 1)"
  [ "$expected" = "$actual" ] || fail "安装包不完整（校验和对不上），请再运行一次。"
}

# 那个目录里的 atm 是我们放的链接。
ours() {
  case "$(readlink "$1/atm" 2>/dev/null || true)" in
    */"$NAME.app/Contents/MacOS/atm") return 0 ;;
    *) return 1 ;;
  esac
}

# 让终端里能直接用 atm：放进已经在 PATH 上、自己写得了的目录。
link_cli() {
  local target="$1/Contents/MacOS/atm" folder=""
  for folder in "$HOME/.local/bin" /opt/homebrew/bin /usr/local/bin ""; do
    case ":$PATH:" in *":$folder:"*) [ ! -w "$folder" ] || break ;; esac
  done
  if [ -z "$folder" ]; then
    folder="$HOME/.local/bin"
    mkdir -p "$folder"
    echo "要在终端里用 atm，先运行：echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zprofile"
  fi
  if ours "$folder" || [ ! -e "$folder/atm" ]; then
    ln -sfn "$target" "$folder/atm"
  else
    echo "$folder/atm 已经是别的程序，没有替换；命令行在 $target"
  fi
}

unlink_cli() {
  local folder
  for folder in "$HOME/.local/bin" /opt/homebrew/bin /usr/local/bin; do
    ! ours "$folder" || rm -f "$folder/atm"
  done
}

# 上一个刚退出时，系统有一小会儿既装不上登录项也打不开程序。
retry() {
  local tries
  for tries in 1 2 3 4 5; do
    ! "$@" 2>/dev/null || return 0
    [ "$tries" = 5 ] || sleep 1
  done
  return 1
}

# 登录项装上就会在后台起来一份；没装上（比如在 SSH 里）时由下面的 open 来开。
start_app() {
  [ ! -f "$PLIST" ] || retry launchctl bootstrap "$DOMAIN" "$PLIST" || true
  retry open "$1" || echo "没能打开窗口，请到「应用程序」里打开 ${NAME}。"
}

# 换不上新的：旧的放回原处、重新打开，不让这台上的 ATM 就此停着。
keep_old() {
  if [ ! -d "$1" ] && ! mv "$STAGE/old.app" "$1"; then
    local kept="$STAGE/old.app"
    # 里面是唯一一份原来的程序：不清掉。
    STAGE=""
    fail "没能把原来的程序放回 ${1}。它在 ${kept}：移回去再打开，或再运行一次安装的命令。"
  fi
  start_app "$1"
  fail "没能替换 ${1}，已重新打开原来的版本。
如果系统提示拦下了「终端」：系统设置 → 隐私与安全性 → App 管理，允许「终端」，再运行一次。"
}

install() {
  local old app folder login=on
  old="$(installed_app)"
  if [ -n "$old" ]; then
    app="$old"
    # 用户在设置里关掉过「登录时启动」：升级不替他打开。
    [ -f "$PLIST" ] || login=off
  elif [ -w /Applications ]; then
    app="/Applications/$NAME.app"
  else
    app="$HOME/Applications/$NAME.app"
  fi
  folder="$(dirname "$app")"
  mkdir -p "$folder"
  # 和目标放在同一个目录里：换上去只是改名，不会留下装了一半的程序。
  STAGE="$(mktemp -d "$folder/.atm-install.XXXXXX")" || fail "没有权限写 $folder"
  trap cleanup EXIT
  fetch
  tar -xzf "$PACKAGE" -C "$STAGE"
  codesign --verify --deep --strict "$STAGE/$NAME.app" || fail "安装包里的程序不完整，请再运行一次。"
  if [ -n "$old" ]; then
    stop_app "$old"
    mv "$old" "$STAGE/old.app" || keep_old "$old"
  fi
  if ! mv "$STAGE/$NAME.app" "$app"; then
    [ -z "$old" ] || keep_old "$old"
    fail "没能放进 ${folder}。"
  fi
  "$app/Contents/MacOS/$NAME" --login-item "$login" ||
    echo "没能设好「登录时启动」，可以在 ATM 的设置里再开一次。"
  start_app "$app"
  link_cli "$app"
  echo "ATM 已装好：$app"
  echo "连接另一台电脑：设置 → 多台电脑。"
}

uninstall() {
  local app
  app="$(installed_app)"
  [ -n "$app" ] || fail "没有装 ATM。"
  stop_app "$app"
  rm -f "$PLIST"
  unlink_cli
  rm -rf "$app" "$HOME/Library/WebKit/$LABEL" "$HOME/Library/Caches/$LABEL"
  defaults delete "$LABEL" 2>/dev/null || true
  echo "ATM 已卸载，数据还在："
  echo "  ${ATM3_DATA_DIR:-$SUPPORT/AyanamiTaskManager3}"
  echo "不要了就把它移到废纸篓。"
}

main() {
  local action=install
  PACKAGE=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --uninstall) action=uninstall ;;
      --file)
        [ $# -ge 2 ] || fail "--file 后面要跟安装包的路径"
        PACKAGE="$2"
        shift
        ;;
      *) fail "不认识的参数：${1}（可用：--file <安装包>、--uninstall）" ;;
    esac
    shift
  done
  check_mac
  "$action"
}

main "$@" </dev/null
