# Linux amd64 release builder. Pin the base and use Ubuntu's standard APT sources.
FROM ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391

ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get -o APT::Update::Error-Mode=any update \
    && apt-get install -y --no-install-recommends \
      ca-certificates curl git unzip build-essential pkg-config libssl-dev cmake libclang-dev \
      libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
      file patchelf libfuse2t64 squashfs-tools desktop-file-utils xdg-utils rpm \
    && dpkg-query -W > /usr/local/share/release-packages.txt \
    && rm -rf /var/lib/apt/lists/*

# Tauri's linuxdeploy AppImages must work without a privileged FUSE mount.
ENV APPIMAGE_EXTRACT_AND_RUN=1
