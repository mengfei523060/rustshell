//! 系统钥匙串封装（P1 实现，PLAN §5 步骤 1.3）：
//! service="rustshell", username=<session_id>；密码/passphrase 绝不入库、不落 IPC 明文。
