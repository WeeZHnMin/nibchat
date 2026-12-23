import { invoke } from "@tauri-apps/api/core";

const STORAGE_KEY = "nibchat.doubao.work.selection";
const FALLBACK_MODEL = {
  key: "9",
  name: "豆包 2.1 Auto",
  tag: "小额免费",
  defaultReasoning: 8,
  reasoningOptions: [
    { level: 8, name: "自动" },
    { level: 3, name: "低" },
    { level: 4, name: "中" },
    { level: 5, name: "高" },
  ],
  extraParams: { total_window_size: "256000" },
};

let catalog = [];
let defaultKey = FALLBACK_MODEL.key;
let loading = null;
let quotaLoading = null;
let quota = { status: "idle", remaining: "", items: [], error: "", updatedAt: 0 };
let selected = restore() ?? {
  key: FALLBACK_MODEL.key,
  name: FALLBACK_MODEL.name,
  tag: FALLBACK_MODEL.tag,
  effortLevel: 8,
  effortName: "自动",
};

function restore() {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) || "null");
    if (!saved || typeof saved.key !== "string" || !Number.isFinite(saved.effortLevel)) return null;
    return {
      key: saved.key,
      name: typeof saved.name === "string" ? saved.name : saved.key,
      tag: typeof saved.tag === "string" ? saved.tag : "",
      effortLevel: saved.effortLevel,
      effortName: typeof saved.effortName === "string" ? saved.effortName : "自动",
    };
  } catch {
    return null;
  }
}

function persist() {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(selected));
  } catch {}
}

function notify() {
  window.dispatchEvent(new CustomEvent("nibchat:work-selection-changed"));
}

function pickEffort(model, level) {
  return (
    model.reasoningOptions.find((option) => option.level === level)
    || model.reasoningOptions.find((option) => option.level === model.defaultReasoning)
    || model.reasoningOptions[0]
  );
}

function selectFrom(model, level) {
  const effort = pickEffort(model, level);
  selected = {
    key: model.key,
    name: model.name,
    tag: model.tag || "",
    effortLevel: effort.level,
    effortName: effort.name,
  };
  persist();
}

export async function loadWorkModels({ force = false } = {}) {
  if (!force && catalog.length) return catalog;
  if (loading) return loading;
  loading = invoke("doubao_work_models")
    .then((result) => {
      const list = Array.isArray(result?.models) ? result.models : [];
      if (!list.length) throw new Error("豆包没有返回可用的云电脑模型");
      catalog = list;
      defaultKey = result.defaultKey || list[0].key;
      const same = catalog.find((model) => model.key === selected.key);
      if (same) {
        selectFrom(same, selected.effortLevel);
      } else {
        const fallback = catalog.find((model) => model.key === defaultKey) || catalog[0];
        selectFrom(fallback, fallback.defaultReasoning);
      }
      notify();
      return catalog;
    })
    .finally(() => {
      loading = null;
    });
  return loading;
}

export function currentWorkSelection() {
  return { ...selected };
}

export function currentWorkModel() {
  return (
    catalog.find((model) => model.key === selected.key)
    || catalog.find((model) => model.key === defaultKey)
    || catalog[0]
    || FALLBACK_MODEL
  );
}

export function currentWorkEfforts() {
  return currentWorkModel().reasoningOptions ?? FALLBACK_MODEL.reasoningOptions;
}

export function setWorkModel(key) {
  const model = catalog.find((item) => item.key === key);
  if (!model) return false;
  selectFrom(model, model.defaultReasoning);
  notify();
  return true;
}

export function setWorkEffort(level) {
  const model = currentWorkModel();
  const option = (model.reasoningOptions ?? []).find((item) => item.level === level);
  if (!option) return false;
  selected = { ...selected, effortLevel: option.level, effortName: option.name };
  persist();
  notify();
  return true;
}

export function displayWorkModelName(model = currentWorkModel()) {
  return model?.key === "9" ? "云电脑" : (model?.name || selected.name);
}

export function currentWorkQuota() {
  return { ...quota, items: [...quota.items] };
}

export async function refreshWorkQuota({ force = false } = {}) {
  if (quotaLoading) return quotaLoading;
  if (!force && quota.status === "ready" && Date.now() - quota.updatedAt < 15000) {
    return currentWorkQuota();
  }
  const previousRemaining = quota.remaining;
  const previousItems = quota.items;
  quota = { ...quota, status: "loading", error: "" };
  notify();
  quotaLoading = invoke("doubao_work_quota")
    .then((result) => {
      quota = {
        status: "ready",
        remaining: String(result?.remaining ?? ""),
        items: Array.isArray(result?.items) ? result.items : [],
        error: "",
        updatedAt: Date.now(),
      };
      notify();
      return currentWorkQuota();
    })
    .catch((error) => {
      quota = {
        status: "error",
        remaining: previousRemaining,
        items: previousItems,
        error: String(error),
        updatedAt: Date.now(),
      };
      notify();
      throw error;
    })
    .finally(() => {
      quotaLoading = null;
    });
  return quotaLoading;
}
