# Nobody's MCP

一個給台灣小人物用的 MCP 工具箱

## 幹嘛用

| 工具 | 用途 |
|------|-------------|
| `ddg` | 透過 DuckDuckGo 搜尋網頁並回傳結果 |
| `s2twp` | 將內文的簡體中文用詞轉換為台灣繁體中文用詞, 讓 AI 回答看起來舒服一點 |

## 怎麼用

### AnythingLLM

詳細資訊請參考 [MCP Compatibility / Forwarding user & workspace identity](https://docs.anythingllm.com/mcp-compatibility/overview#forwarding-user--workspace-identity)

```json
{
  "mcpServers": {
    "Nobody's MCP": {
      "type": "streamable",
      "url": "http://localhost:55852/mcp",
      "anythingllm": {
        "autoStart": true
      }
    }
  }
}
```

### Zoo Code (VSCode Extension)

詳細資訊請參考 [MCP / Using MCP in Zoo Code](https://docs.zoocode.dev/features/mcp/using-mcp-in-roo#streamable-http-transport)

```json
{
  "mcpServers": {
    "Nobody's MCP": {
      "type": "streamable-http",
      "url": "http://localhost:55852/mcp",
      "alwaysAllow": ["ddg", "s2twp"],
      "disabled": false
    }
  }
}
```

## Build

```bash
cargo build --release
```

**Optional:** Install [`mold`](https://github.com/rui314/mold) for 5-10x faster linking.

```bash
# Ubuntu/Debian
sudo apt install mold

# Arch
sudo pacman -S mold

# Verify
which mold && mold --version
```

## Run

```bash
./target/release/nobodys_mcp
```

Server listens on `http://0.0.0.0:55852/mcp` by default.

To customize, edit [`config.json`](config.json):

```json
{
  "server_name": "nobodys_mcp",
  "version": "0.1.0",
  "host": "0.0.0.0",
  "port": 55852,
  "endpoint": "/mcp"
}
```

## License

[MIT](LICENSE)
