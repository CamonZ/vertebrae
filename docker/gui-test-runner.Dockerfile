# Build the native Podman engine at the minimum version exercised by this
# runner. Debian trixie's packaged engine predates the adapter's 5.6 floor.
FROM golang:1.24-trixie AS podman-build
RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc make pkg-config libseccomp-dev git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
RUN git clone https://github.com/containers/podman.git /podman \
    && cd /podman \
    && git checkout 1f951695466168db2c5aa98b990379574043f9f3 \
    && make BUILDTAGS="seccomp exclude_graphdriver_btrfs exclude_graphdriver_devicemapper containers_image_openpgp" bin/podman

# Build the WebDriver executable with the same pinned Forge as the CI jobs.
FROM rust:1.99.1-slim-trixie AS driver-build
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates \
    && curl -fsSL https://raw.githubusercontent.com/0xtlt/forge/971009de17c8291a6086274a6cd971573eedddd0/install.sh -o /tmp/install-forge.sh \
    && sh /tmp/install-forge.sh --version v0.1.8 \
    && /root/.forge/bin/forge install --locked --root /opt/driver tauri-driver@2.2.0 \
    && /opt/driver/bin/tauri-driver --help

# Matches rust-toolchain.toml so the image toolchain is the one Cargo uses.
FROM rust:1.99.1-slim-trixie
LABEL org.opencontainers.image.source=https://github.com/CamonZ/vertebrae

# System dependencies for Tauri (WebKitGTK) and headless rendering (Xvfb)
RUN apt-get update && apt-get install -y --no-install-recommends \
    # Tauri build dependencies
    libwebkit2gtk-4.1-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    libssl-dev \
    pkg-config \
    build-essential cmake libclang-dev \
    # Headless display
    xvfb \
    xauth \
    x11-utils \
    # WebKitWebDriver (used by tauri-driver)
    webkit2gtk-driver \
    # Native rootless Podman dependencies and standalone Compose provider.
    # The packaged Podman supplies runtime configuration/helpers; its CLI is
    # replaced below with the pinned engine built above.
    podman \
    nftables \
    uidmap \
    slirp4netns \
    passt \
    fuse-overlayfs \
    python3-venv \
    # Utilities
    curl unzip \
    ca-certificates \
    git \
    && rm -rf /var/lib/apt/lists/*

COPY --from=podman-build /podman/bin/podman /usr/local/bin/podman
RUN useradd --create-home --uid 1000 --shell /bin/bash podmantest \
    && echo 'podmantest:100000:65536' > /etc/subuid \
    && echo 'podmantest:100000:65536' > /etc/subgid

# GUI acceptance uses Bun for installs, sidecar scripts, and Vite.
ARG BUN_VERSION=1.4.2
RUN set -eu; \
    case "$(dpkg --print-architecture)" in \
      amd64) asset=bun-linux-x64-baseline; sha=c678040f14fe0440eb839d37cbd0ce4c051a32da72806ac97de6a6aab6bf728f ;; \
      arm64) asset=bun-linux-aarch64; sha=54328bbc2d9c8e0c9f892c544d66c57a83b84139e34909e5ee81758f1ac8fda7 ;; \
      *) echo "unsupported architecture" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/$asset.zip" -o /tmp/bun.zip; \
    echo "$sha  /tmp/bun.zip" | sha256sum -c -; \
    unzip -p /tmp/bun.zip "$asset/bun" > /usr/local/bin/bun; \
    chmod 755 /usr/local/bin/bun; \
    rm /tmp/bun.zip; \
    test "$(bun --version)" = "$BUN_VERSION"

# Install tauri-driver for WebDriver protocol support
COPY --from=driver-build /opt/driver/bin/tauri-driver /usr/local/cargo/bin/tauri-driver

# Keep Docker binaries out of the final runner. Exercise the Docker-free provider.
RUN python3 -m venv /opt/podman-compose \
    && /opt/podman-compose/bin/pip install --no-cache-dir podman-compose==1.5.0 \
    && ln -s /opt/podman-compose/bin/podman-compose /usr/local/bin/podman-compose \
    && test -z "$(find /usr /opt /bin /sbin -name docker -o -name docker-compose)"

# Podman recommends this DNS helper; nested Compose stacks require it.
RUN apt-get update && apt-get install -y --no-install-recommends aardvark-dns \
    && rm -rf /var/lib/apt/lists/*

# Prepare the global GUI config directory
RUN mkdir -p /root/.config/vertebrae

# The GUI acceptance image models a normal user install: the managed links for
# vtb, vtb-daemon, and vtb-gate live here and are discoverable by GUI child
# processes as well as the acceptance harness.
ENV PATH="/root/.local/bin:${PATH}"

WORKDIR /app
