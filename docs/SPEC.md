# nobodys_mcp — Specification

## Overview

MCP service for nobody.

## Goals

- 提供 `ddg` tool：透過 DuckDuckGo 搜尋網頁並回傳結果
- 提供 `s2twp` tool：將內文的簡體用詞改為台灣用詞, 使用 zhhz 處理避免依賴原生 libopencc

## Non-Goals

- 不作為 general-purpose web scraper
- 不支援需要登入才能存取的外部服務
- 不提供資料持久化 / 儲存功能

## Architecture

### High-Level Design

```mermaid
flowchart LR
    A[MCP Client - AnythingLLM]
    B[MCP Server - nobodys_mcp]
    D["Tool: ddg"]
    G["Tool: s2twp"]
    H[DuckDuckGo]

    A <-->|Streamable HTTP| B
    B --> D
    B --> G
    D -->|HTTP| H
```

### Components

| Component | Responsibility |
|-----------|---------------|
| Server | MCP protocol handling, Streamable HTTP transport |
| Tools | Individual capabilities exposed to the LLM (`ddg`, `s2twp`) |
| External Clients | HTTP clients for DuckDuckGo |

## Tools

### `ddg`

- **Description:** 透過 DuckDuckGo 搜尋網頁並回傳結果
- **Input Schema:**
  ```json
  {
    "type": "object",
    "properties": {
      "query": {
        "type": "string",
        "description": "搜尋關鍵字"
      },
      "max_results": {
        "type": "integer",
        "description": "回傳結果數量上限",
        "default": 5
      }
    },
    "required": ["query"]
  }
  ```
- **Output:**
  ```json
  {
    "content": [{
      "type": "text",
      "text": "1. Title - URL - Snippet\n2. ..."
    }]
  }
  ```
- **Errors:**
  - 網路連線失敗
  - DuckDuckGo 回應格式異常

---

### `s2twp`

- **Description:** 將內文的簡體中文用詞轉換為台灣繁體中文用詞
- **Input Schema:**
  ```json
  {
    "type": "object",
    "properties": {
      "text": {
        "type": "string",
        "description": "要轉換的簡體中文文字"
      }
    },
    "required": ["text"]
  }
  ```
- **Output:**
  ```json
  {
    "content": [{
      "type": "text",
      "text": "轉換後的繁體中文文字"
    }]
  }
  ```
- **Errors:**
  - 輸入文字為空

## Transport & Configuration

- **Transport:** Streamable HTTP
- **Default endpoint:** `POST http://localhost:55852/mcp`

### Server Config (`config.json`)

```json
{
  "server_name": "nobodys_mcp",
  "version": "0.1.0",
  "host": "0.0.0.0",
  "port": 55852,
  "endpoint": "/mcp"
}
```

### Client Connection (AnythingLLM)

```json
{
  "mcpServers": {
    "nobodys_mcp": {
      "url": "http://<host>:55852/mcp"
    }
  }
}
```

## API / Protocol Compliance

- **MCP spec version:** `2025-03-26`
- **Protocol:** JSON-RPC 2.0
- **Transport:** Streamable HTTP
- **Session mode:** Stateless

### Required Methods

| Method | Purpose |
|--------|---------|
| `initialize` | 交換 capability 與 protocol version |
| `notifications/initialized` | Client 確認初始化完成 |
| `tools/list` | 回傳可用 tools 清單 |
| `tools/call` | 執行指定 tool |

### Declared Capabilities

```json
{
  "capabilities": {
    "tools": {}
  }
}
```

> 本 server 僅實作 `tools` capability，不提供 `resources` 或 `prompts`。

## Constraints & Assumptions

### Constraints

- **Language:** Rust (edition 2021)
- **MCP SDK:** `rmcp` crate
- **HTTP framework:** Axum（由 `rmcp` 內建 Streamable HTTP server）
- **無外部 API key** — DuckDuckGo 為 public access / scrape
- **無 authentication / authorization** — 開放存取
- **單實例部署** — 不支援多節點 / clustering

### Assumptions

- DuckDuckGo 在執行時可用
- 網路連線穩定，無 proxy / firewall 阻擋 outbound HTTP
- Client（AnythingLLM）與 Server 位於同一 network 或可透過 HTTP 到達
- Tool 回應時間可接受同步 JSON response（無需 SSE streaming）

## Change Log

| Date | Change | Author |
|------|--------|--------|
| 2026-11-26 | Initial spec skeleton | ... |
| 2026-12-09 | 依據 Goals 清理：移除未實作的 `hello`、`cve`、`price`、`obscura`，修正 `web_search` → `ddg`，收斂架構圖與組件表至 `ddg`、`s2twp` | ... |
