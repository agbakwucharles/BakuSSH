# A disposable SSH server for the integration tests. Never expose it to a network.
ARG BASE=debian:12
FROM ${BASE}
RUN if command -v apt-get >/dev/null; then \
      apt-get update && apt-get install -y --no-install-recommends openssh-server procps && rm -rf /var/lib/apt/lists/*; \
    else \
      dnf install -y openssh-server procps-ng hostname && dnf clean all; \
    fi \
 && mkdir -p /run/sshd && ssh-keygen -A \
 && useradd -m -s /bin/bash tester && usermod -p '*' tester
COPY key.pub /home/tester/.ssh/authorized_keys
RUN chown -R tester: /home/tester/.ssh && chmod 700 /home/tester/.ssh && chmod 600 /home/tester/.ssh/authorized_keys
EXPOSE 22
CMD ["/usr/sbin/sshd", "-D", "-e", "-o", "PasswordAuthentication=no", "-o", "PermitRootLogin=no", "-o", "MaxStartups=100"]
