#!/usr/bin/env bash
# A throwaway Ubuntu VM for GridLock's live tests (tests/live_all.rs).
# Headless QEMU/KVM, reachable only from this PC over SSH on 127.0.0.1:2222.
#
#   tools/live/linux-vm.sh up             download the cloud image once, create and start the VM
#   tools/live/linux-vm.sh ssh [cmd]      run a command in it (or open a shell)
#   tools/live/linux-vm.sh push <file>... copy files to the VM's home folder
#   tools/live/linux-vm.sh down           shut it down
#   tools/live/linux-vm.sh destroy        shut it down and delete its disk
set -euo pipefail
DIR="${GRIDLOCK_VM_DIR:-$HOME/.cache/gridlock-vm}"
IMG_URL="https://cloud-images.ubuntu.com/releases/resolute/release/ubuntu-26.04-server-cloudimg-amd64.img"
SUMS_URL="https://cloud-images.ubuntu.com/releases/resolute/release/SHA256SUMS"
PORT=2222
SSH_OPTS=(-i "$DIR/id" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o SendEnv=-LC_* -o SendEnv=-LANG)

running() { [ -f "$DIR/linux.pid" ] && kill -0 "$(cat "$DIR/linux.pid")" 2>/dev/null; }

case "${1:-}" in
up)
    mkdir -p "$DIR/seed" && cd "$DIR"
    if [ ! -f ubuntu-26.04.img ]; then
        curl -sL --fail -o SHA256SUMS "$SUMS_URL"
        curl -L --fail -o ubuntu-26.04.img.part "$IMG_URL"
        want=$(grep 'ubuntu-26.04-server-cloudimg-amd64.img$' SHA256SUMS | cut -d' ' -f1)
        [ "$(sha256sum ubuntu-26.04.img.part | cut -d' ' -f1)" = "$want" ] || { echo "checksum mismatch" >&2; exit 1; }
        mv ubuntu-26.04.img.part ubuntu-26.04.img
    fi
    [ -f id ] || ssh-keygen -q -t ed25519 -f id -N '' -C gridlock-vm
    if [ ! -f linux.qcow2 ]; then
        qemu-img create -q -f qcow2 -F qcow2 -b ubuntu-26.04.img linux.qcow2 24G
        cat > seed/user-data <<SEED
#cloud-config
hostname: gridlock-vm
users:
  - name: player
    gecos: Test Player
    groups: [sudo, adm]
    sudo: "ALL=(ALL) NOPASSWD:ALL"
    shell: /bin/bash
    lock_passwd: true
    ssh_authorized_keys:
      - $(cat id.pub)
ssh_pwauth: false
SEED
        printf 'instance-id: gridlock-vm-1\nlocal-hostname: gridlock-vm\n' > seed/meta-data
        genisoimage -quiet -output seed.iso -volid cidata -joliet -rock seed/user-data seed/meta-data
    fi
    if running; then
        echo "already running"
        exit 0
    fi
    nice -n 10 qemu-system-x86_64 -name gridlock-linux -machine q35,accel=kvm -cpu host -smp 4 -m 4096 \
        -drive file=linux.qcow2,if=virtio,format=qcow2 -drive file=seed.iso,media=cdrom,readonly=on \
        -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$PORT-:22" \
        -display none -serial file:linux-serial.log -daemonize -pidfile linux.pid
    echo "started; waiting for SSH"
    for _ in $(seq 60); do
        if ssh "${SSH_OPTS[@]}" -p "$PORT" player@127.0.0.1 true 2>/dev/null; then
            echo "ready"
            exit 0
        fi
        sleep 3
    done
    echo "no SSH after 3 minutes; see $DIR/linux-serial.log" >&2
    exit 1
    ;;
ssh)
    shift
    ssh "${SSH_OPTS[@]}" -p "$PORT" player@127.0.0.1 "$@"
    ;;
push)
    shift
    scp -q "${SSH_OPTS[@]}" -P "$PORT" -r "$@" player@127.0.0.1:
    ;;
down)
    if running; then
        ssh "${SSH_OPTS[@]}" -p "$PORT" player@127.0.0.1 sudo poweroff 2>/dev/null || true
        sleep 5
        if running; then kill "$(cat "$DIR/linux.pid")"; fi
    fi
    echo "stopped"
    ;;
destroy)
    if running; then kill "$(cat "$DIR/linux.pid")"; fi
    rm -f "$DIR/linux.qcow2" "$DIR/seed.iso" "$DIR/linux.pid" "$DIR/linux-serial.log"
    echo "disk deleted (the downloaded image is kept in $DIR)"
    ;;
*)
    sed -n '2,10p' "$0"
    exit 2
    ;;
esac
