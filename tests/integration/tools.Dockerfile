# Real third-party tools for the integration tier: sigrok-cli (demo driver),
# Hamlib (rigctld with the dummy rig), Subversion (svnserve + client).
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends sigrok-cli libhamlib-utils subversion && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /repos && svnadmin create /repos/proj && \
    printf '[general]\nanon-access = read\nauth-access = write\npassword-db = passwd\n' > /repos/proj/conf/svnserve.conf && \
    printf '[users]\nme = mepass\nalice = alicepass\n' > /repos/proj/conf/passwd && \
    chmod -R a+rwX /repos
