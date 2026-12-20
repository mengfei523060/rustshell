//! russh 连接核心（P1 实现，PLAN §3.2）：认证 Handler（密码/公钥/keyboard-interactive）、
//! known_hosts 校验与指纹确认、代理 stream 包装（SOCKS5/HTTP CONNECT）、keepalive。
