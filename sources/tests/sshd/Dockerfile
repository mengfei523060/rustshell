# 一次性测试 sshd（PLAN P0.5 集成测试）。
# 预置：testuser（密码 testpass + 烘焙 ed25519 测试公钥）。
# ⚠️ 凭据为一次性测试用途，绝不可用于任何真实环境。
FROM debian:bookworm-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends openssh-server \
 && rm -rf /var/lib/apt/lists/*

# 测试用户 + 密码（密码认证测试用）
RUN useradd -m -s /bin/bash testuser \
 && echo 'testuser:testpass' | chpasswd

# 烘焙测试公钥（公钥认证测试用；私钥在 sshd/test_keys/ 随仓库分发，一次性凭据）
RUN mkdir -p /home/testuser/.ssh
COPY sshd/test_keys/id_ed25519.pub /home/testuser/.ssh/authorized_keys
RUN chmod 700 /home/testuser/.ssh \
 && chmod 600 /home/testuser/.ssh/authorized_keys \
 && chown -R testuser:testuser /home/testuser/.ssh

# sshd 运行配置：允许密码 + 公钥认证；禁 root
RUN ssh-keygen -A \
 && mkdir -p /run/sshd \
 && printf '%s\n' \
    'PermitRootLogin no' \
    'PasswordAuthentication yes' \
    'PubkeyAuthentication yes' \
    'KbdInteractiveAuthentication no' \
    'UsePAM no' \
    > /etc/ssh/sshd_config.d/50-test.conf

EXPOSE 22
CMD ["/usr/sbin/sshd", "-D", "-e"]
