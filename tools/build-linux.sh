#!/bin/sh
# forge runner of the Linux binaries (forge-linux.conf, `runner {linux}`): the cargo arguments are forge's, appended.
# WARNING the target lives in memory (/dev/shm), never on a Windows drive seen through WSL (slow, and SSD wear).
# Installing is a separate gesture: `install -m 755 /dev/shm/forge-linux/release/stack <folder on the PATH>`.
set -e
cd "$(dirname "$0")/.."
CARGO_TARGET_DIR=/dev/shm/forge-linux cargo "$@"
