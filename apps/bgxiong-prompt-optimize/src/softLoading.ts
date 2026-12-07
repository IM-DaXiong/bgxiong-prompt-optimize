/** Soft-loading copy aligned with the BigBear free-canvas prompt-optimize live line. */

export type SoftLoadingState = {
  stage: string;
  requestChars?: number;
  receivedChars: number;
  round?: number;
  roundLimit?: number;
  waitStartedAtMs?: number;
  lastActivityMs?: number;
};

export function applyStreamEvent(
  current: SoftLoadingState,
  event: {
    kind: string;
    status?: string | null;
    requestChars?: number | null;
    receivedChars?: number | null;
    round?: number | null;
    roundLimit?: number | null;
  },
  nowMs: number,
): SoftLoadingState {
  const next: SoftLoadingState = { ...current };
  if (typeof event.round === "number" && event.round > 0) next.round = event.round;
  if (typeof event.roundLimit === "number" && event.roundLimit > 0) next.roundLimit = event.roundLimit;
  if (typeof event.requestChars === "number" && event.requestChars >= 0) {
    next.requestChars = event.requestChars;
  }
  if (event.kind === "reset") {
    next.stage = event.status || "submitting";
    next.receivedChars = 0;
    next.waitStartedAtMs = nowMs;
    next.lastActivityMs = nowMs;
    return next;
  }
  if (typeof event.receivedChars === "number" && event.receivedChars >= 0) {
    next.receivedChars = event.receivedChars;
  }
  if (event.kind === "delta") {
    next.stage = "receiving";
    next.lastActivityMs = nowMs;
    return next;
  }
  if (event.kind === "status" || event.status) {
    const stage = event.status || current.stage || "waiting_body";
    next.stage = stage;
    if (stage === "waiting_body" || stage === "submitting") {
      next.waitStartedAtMs = next.waitStartedAtMs ?? nowMs;
    }
    next.lastActivityMs = nowMs;
  }
  return next;
}

export function formatSoftLoading(state: SoftLoadingState, nowMs: number): string {
  const stage = state.stage || "submitting";
  let body: string;
  if (stage === "submitting" || stage === "connecting") {
    body = state.requestChars != null && state.requestChars > 0
      ? `正在提交优化请求 · 发送 ${state.requestChars.toLocaleString()} 字`
      : "正在提交优化请求";
  } else if (stage === "waiting_body" || stage === "queued" || stage === "working"
    || stage === "running" || stage === "generating" || stage === "upstream_activity") {
    const started = state.waitStartedAtMs;
    const waited = started == null ? 0 : Math.max(0, nowMs - started);
    if (state.requestChars != null && state.requestChars > 0 && waited < 1000) {
      body = `优化提示词中 · 已发送 ${state.requestChars.toLocaleString()} 字`;
    } else if (waited >= 1000) {
      const seconds = Math.floor(waited / 1000);
      body = `优化提示词中 · 等待模型返回 · 已等待 ${seconds} 秒`;
    } else {
      body = "优化提示词中 · 等待模型返回";
    }
  } else if (stage === "receiving") {
    body = `优化提示词中 · 已接收 ${state.receivedChars.toLocaleString()} 字符`;
    if (state.lastActivityMs != null && nowMs - state.lastActivityMs >= 3000) {
      const silent = Math.floor((nowMs - state.lastActivityMs) / 1000);
      body += ` · 距上次返回 ${silent} 秒`;
    }
  } else if (stage === "validating") {
    body = "正在校验优化结果";
  } else {
    body = "优化提示词中…";
  }
  const round = state.round && state.roundLimit
    ? `复审 ${state.round}/${state.roundLimit}`
    : "";
  return [round, body].filter(Boolean).join(" · ");
}
