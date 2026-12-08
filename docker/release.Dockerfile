# Linux amd64 release builder. Both the base and apt repository view are pinned.
FROM ubuntu:26.04@sha256:59ece4bf6b7ecc5850550e13c2703fd252715fa4b0108bddb402651f68274c4c

ARG DEBIAN_FRONTEND=noninteractive
RUN printf '%s\n' \
      'Types: deb' \
      'URIs: https://snapshot.ubuntu.com/ubuntu/20261207T000000Z/' \
      'Suites: resolute resolute-updates resolute-security' \
      'Components: main restricted universe multiverse' \
      'Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg' \
      'Check-Valid-Until: no' \
      > /etc/apt/sources.list.d/ubuntu.sources \
    # Bootstrap TLS roots using apt's signed metadata and package hashes.
    # Ubuntu's minimal base has no CA bundle; only this bootstrap skips TLS
    # peer verification. All subsequent downloads use the installed CA roots.
    && apt-get -o Acquire::https::Verify-Peer=false -o APT::Update::Error-Mode=any update \
    && apt-get -o Acquire::https::Verify-Peer=false install -y --no-install-recommends ca-certificates \
    && apt-get -o APT::Update::Error-Mode=any update \
    && apt-get install -y --no-install-recommends \
      ca-certificates curl git build-essential pkg-config libssl-dev cmake libclang-dev \
      gcc-aarch64-linux-gnu g++-aarch64-linux-gnu \
      libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
      file patchelf libfuse2t64 squashfs-tools desktop-file-utils xdg-utils rpm \
    && dpkg-query -W > /usr/local/share/release-packages.txt \
    && rm -rf /var/lib/apt/lists/*

# Tauri's linuxdeploy AppImages must work without a privileged FUSE mount.
ENV APPIMAGE_EXTRACT_AND_RUN=1
