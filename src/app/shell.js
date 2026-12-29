import { icon } from "./icons";
import { settingsViewHtml } from "../settings/layout";
import { knowledgeViewHtml } from "../settings/knowledge-view";

export function renderShell() {
  document.querySelector("#app").innerHTML = `
    <main class="window-shell">
      <header class="titlebar" data-tauri-drag-region>
        <div class="titlebar-actions">
          <button class="icon-button" id="minimize" type="button" aria-label="最小化" title="最小化">${icon("minimize")}</button>
          <button class="icon-button" id="pin" type="button" aria-label="钉在桌面" aria-pressed="false" title="钉在桌面">${icon("pin")}</button>
          <button class="icon-button" id="new-chat" type="button" aria-label="新对话" title="新对话">${icon("newChat")}</button>
        </div>
        <div class="titlebar-title" id="titlebar-title" data-tauri-drag-region></div>
        <div class="titlebar-actions titlebar-actions--right">
          <button class="icon-button icon-button--text" id="translate-button" type="button" aria-label="打开翻译窗口" title="翻译">译</button>
          <button class="icon-button" id="history-button" type="button" aria-label="历史会话" aria-controls="history-view" aria-expanded="false" title="历史会话">${icon("history")}</button>
          <button class="icon-button" id="settings-button" type="button" aria-label="设置" aria-controls="settings-view" aria-expanded="false" title="设置">${icon("settings")}</button>
        </div>
      </header>
      <section class="conversation" id="conversation" aria-label="聊天内容">
        <div class="empty-state" id="empty-state">
          <span class="empty-mark">NibChat</span>
          <span class="empty-rule" aria-hidden="true"></span>
          <span class="empty-tagline">读文件 · 跑命令</span>
          <div class="empty-invite" id="empty-invite" hidden>
            <button class="empty-invite-action" id="empty-invite-login" type="button">登录 / 注册</button>
          </div>
        </div>
      </section>
      <section class="history-view" id="history-view" aria-label="历史会话" tabindex="-1" hidden>
        <header class="settings-header">
          <button class="icon-button" id="history-back" type="button" aria-label="返回聊天" title="返回聊天">${icon("back")}</button>
          <h1>历史会话</h1>
        </header>
        <p class="history-hint">↑ ↓ 选择 · Enter 打开 · Esc 返回</p>
        <div class="history-list" id="history-list" role="listbox" aria-label="历史会话列表" tabindex="0"></div>
      </section>
      <section class="translate-view" id="translate-view" aria-label="翻译" tabindex="-1" hidden></section>
      <section class="settings-view" id="translate-history-view" aria-label="翻译历史" tabindex="-1" hidden>
        <div class="settings-page">
          <header class="settings-header">
            <button class="icon-button" id="translate-history-back" type="button" aria-label="返回翻译" title="返回翻译">${icon("back")}</button>
            <h1>翻译历史</h1>
          </header>
          <div class="history-search">
            <input
              type="search"
              id="translate-history-search"
              class="history-search-input"
              placeholder="搜索原文或译文…"
              autocomplete="off"
              spellcheck="false"
              aria-label="搜索翻译历史"
            />
            <span class="history-search-count" id="translate-history-count"></span>
          </div>
          <div class="translate-history-list" id="translate-history-list" role="list" tabindex="0"></div>
          <p class="history-hint" id="translate-history-empty" hidden></p>
        </div>
      </section>
      ${settingsViewHtml()}
      ${knowledgeViewHtml()}
      <section class="composer" id="composer" aria-label="消息输入区">
        <div class="composer-resize" id="composer-resize" role="separator" aria-orientation="horizontal" aria-label="拖动调整输入框高度" title="拖动调整高度，双击恢复默认"></div>
        <div class="attachment-list" id="attachment-list" hidden></div>
        <textarea id="message-input" rows="1" aria-label="消息" placeholder="发消息..."></textarea>
        <div class="composer-toolbar">
          <button class="icon-button plus-button" id="add-attachment" type="button" aria-label="添加附件" aria-haspopup="menu" aria-expanded="false" title="添加附件">${icon("plus")}</button>
          <button class="thinking-toggle" id="thinking-toggle" type="button" aria-pressed="false" title="开启后模型会先推理再回答">深度思考</button>
          <button class="work-quota-badge" id="work-quota" type="button" hidden aria-label="豆包可用额度" title="点击刷新豆包可用额度">可用额度 …</button>
          <button class="thinking-toggle permission-toggle" id="permission-toggle" type="button" aria-pressed="false" aria-haspopup="menu" aria-expanded="false" title="工具执行权限">每次询问</button>
          <button class="thinking-toggle skill-toggle" id="skill-toggle" type="button" aria-pressed="false" aria-haspopup="menu" aria-expanded="false" title="技能">技能</button>
          <button class="thinking-toggle workspace-toggle" id="workspace-toggle" type="button" aria-haspopup="menu" aria-expanded="false" title="工作目录">目录</button>
          <button class="stop-button" id="stop-generation" type="button" hidden>停止生成</button>
        </div>
      </section>
      <input id="attachment-input" type="file" multiple hidden />
      <input id="folder-input" type="file" webkitdirectory directory multiple hidden />
    </main>
  `;
}
