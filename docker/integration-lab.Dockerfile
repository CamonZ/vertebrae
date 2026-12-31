# A headless location of scripts/integration-lab.py. The build context holds
# only the Linux tools compiled from the checkout.
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git libssl3 socat
RUN useradd --create-home lab
USER lab
WORKDIR /home/lab
# Each location's home volume starts with its own copy of this checkout.
RUN git init --quiet --initial-branch master project \
    && git -C project -c user.name=Lab -c user.email=lab@example.test \
        commit --quiet --allow-empty --message Start
COPY bin/ /usr/local/bin/
# Sacrum schedules nothing at a location that lacks a provider. The acceptance
# suites' mocks need no credentials.
ENV CLAUDE_CODE_PATH=/usr/local/bin/mock-claude CODEX_PATH=/usr/local/bin/mock-codex
# Daemons accept an unencrypted backend only on loopback, so each container
# relays its own port 4000 to Sacrum.
ENTRYPOINT ["bash", "-c", "socat TCP-LISTEN:4000,bind=127.0.0.1,reuseaddr,fork TCP:sacrum:4000 & until { : < /dev/tcp/127.0.0.1/4000; } 2> /dev/null; do sleep 0.05; done; exec \"$@\"", "lab"]
CMD ["vtb-daemon"]
