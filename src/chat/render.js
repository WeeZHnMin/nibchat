import { renderMarkdown, renderPlainWithMath } from "../render/markdown";
import {
  renderCitationsPart,
  renderFilePart,
  renderFolderPart,
  renderImagePart,
  renderMusicPart,
} from "../render/media";

/// 消息内容 → DOM。只负责「把一条 part 变成元素」，不碰流式状态。
export function normalizeParts(message) {
  if (Array.isArray(message.parts)) return message.parts;
  return [{ type: "markdown", text: message.content ?? message.text ?? "" }];
}

export function createReasoningBlock() {
  const wrapper = document.createElement("details");
  wrapper.className = "reasoning-block";
  wrapper.open = true;
  const summary = document.createElement("summary");
  summary.textContent = "思考中";
  const body = document.createElement("div");
  body.className = "reasoning-body";
  wrapper.append(summary, body);
  return {
    element: wrapper,
    setText(value) {
      body.textContent = value;
    },
    finish(seconds) {
      wrapper.open = false;
      summary.textContent = seconds ? `思考完成 · 用时 ${seconds} 秒` : "思考完成";
    },
  };
}

export function createToolBlock() {
  const wrapper = document.createElement("details");
  wrapper.className = "tool-block";
  const summary = document.createElement("summary");
  const label = document.createElement("span");
  label.className = "tool-label";
  const state = document.createElement("span");
  state.className = "tool-state";
  summary.append(label, state);
  const body = document.createElement("div");
  body.className = "tool-body";
  const argsEl = document.createElement("div");
  argsEl.className = "tool-args";
  argsEl.hidden = true;
  const resultEl = document.createElement("pre");
  resultEl.className = "tool-result";
  resultEl.hidden = true;
  body.append(argsEl, resultEl);
  wrapper.append(summary, body);
  const record = { server: "", name: "", arguments: "", result: null, error: null };
  return {
    element: wrapper,
    record,
    setArguments(text) {
      record.arguments = text || "";
      if (!record.arguments) {
        argsEl.hidden = true;
        return;
      }
      argsEl.textContent = `参数：${record.arguments}`;
      argsEl.hidden = false;
    },
    setProgress(note) {
      state.textContent = note || "调用中…";
    },
    setResult(text, error) {
      wrapper.classList.add(error ? "is-error" : "is-done");
      state.textContent = error ? "失败" : "完成";
      record.result = text ?? null;
      record.error = error ?? null;
      if (!text) {
        resultEl.hidden = true;
        return;
      }
      resultEl.textContent = text;
      resultEl.hidden = false;
    },
    describe(server, name) {
      record.server = server || "mcp";
      record.name = name || "tool";
      label.textContent = `${record.server} · ${record.name}`;
      state.textContent = "调用中…";
    },
  };
}

export function createWorkOperationBlock(block) {
  const wrapper = document.createElement("details");
  wrapper.className = "work-operation-block";
  wrapper.open = true;
  const summary = document.createElement("summary");
  const title = document.createElement("span");
  title.className = "work-operation-title";
  const state = document.createElement("span");
  state.className = "work-operation-state";
  summary.append(title, state);
  const body = document.createElement("div");
  body.className = "work-operation-body";
  const command = document.createElement("pre");
  command.className = "work-operation-command";
  const result = document.createElement("pre");
  result.className = "work-operation-result";
  body.append(command, result);
  wrapper.append(summary, body);

  function update(next) {
    const status = next?.status || "running";
    wrapper.classList.toggle("is-running", status === "running");
    wrapper.classList.toggle("is-done", status === "done");
    wrapper.classList.toggle("is-failed", status === "failed");
    title.textContent = next?.title || (status === "running" ? "正在云电脑执行…" : "云电脑操作");
    if (status === "running") {
      state.textContent = "执行中…";
    } else if (status === "failed") {
      state.textContent = next?.exitCode != null ? `退出码 ${next.exitCode}` : "失败";
    } else {
      state.textContent = next?.exitCode != null && next.exitCode !== 0
        ? `退出码 ${next.exitCode}`
        : "完成";
    }
    const text = next?.command || "";
    command.hidden = !text;
    command.textContent = text ? `$ ${text}` : "";
    const output = next?.result || "";
    result.hidden = !output;
    result.textContent = output;
    body.hidden = !text && !output;
  }

  update(block);
  return { element: wrapper, update };
}

export function renderWorkElapsedBlock(block) {
  const element = document.createElement("div");
  element.className = "work-elapsed-block";
  const running = block?.status === "running";
  element.classList.toggle("is-running", running);
  if (running) {
    element.textContent = "☁ 云电脑执行中…";
  } else if (block?.durationSeconds != null) {
    element.textContent = `☁ 云电脑 · 共用时 ${block.durationSeconds} 秒`;
  } else {
    element.textContent = "☁ 云电脑";
  }
  return element;
}

export function renderPart(part, role) {
  if (["markdown", "text"].includes(part.type)) {
    if (role === "user") {
      const text = document.createElement("div");
      text.className = "user-message-text";
      // 用户消息不按 Markdown 解释，但他手打的公式要能看见效果。
      text.append(renderPlainWithMath(part.text || ""));
      return text;
    }
    return renderMarkdown(part.text);
  }
  if (part.type === "reasoning") {
    const block = createReasoningBlock();
    block.setText(part.text || "");
    block.finish(part.seconds);
    return block.element;
  }
  if (part.type === "tool") {
    const block = createToolBlock();
    block.describe(part.server || "mcp", part.name || "tool");
    block.setArguments(part.arguments);
    block.setResult(part.result, part.error);
    return block.element;
  }
  if (part.type === "work-operation") return createWorkOperationBlock(part).element;
  if (part.type === "work-elapsed") return renderWorkElapsedBlock(part);
  if (part.type === "image") return renderImagePart(part);
  if (part.type === "music") return renderMusicPart(part);
  if (part.type === "file") return renderFilePart(part);
  if (part.type === "folder") return renderFolderPart(part);
  if (part.type === "citations") return renderCitationsPart(part);
  return null;
}

export function messageText(message) {
  return normalizeParts(message)
    .filter((part) => ["markdown", "text"].includes(part.type))
    .map((part) => part.text || "")
    .join("\n\n")
    .trim();
}
