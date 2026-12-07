import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "./api";
import SettingsDialog from "./SettingsDialog";
import { IMAGE_HOST, LITERARY_HOST, type BigBearProbeResult, type OptimizeStreamEvent,
  type OptimizeTarget, type ShellConfigInput, type ShellConfigPublic, type SkillListItem,
  type TextChannel } from "./types";
import { Btn, UI_FORM_CONTROL_STYLE, UiChromeSelect } from "./uiChrome";

const emptyConfig: ShellConfigInput = {
  providerKind: "",
  baseUrl: "",
  model: "",
  apiKey: "",
  timeoutSecs: "",
  maxOutputTokens: "",
  skillLibraryRoot: "",
  internalTemplateRoot: "",
  adapterPackageRoot: "",
  localModelPath: "",
  language: "zh",
  supportsVision: false,
  bigbearBindingId: "",
  bigbearModelId: "",
  preferStandalone: false,
  enableThinking: "",
  thinkingEffort: "",
};

function publicToInput(
  saved: Awaited<ReturnType<typeof api.loadConfig>>,
  apiKey: string,
): ShellConfigInput {
  return {
    providerKind: saved.providerKind,
    baseUrl: saved.baseUrl ?? "",
    model: saved.model ?? "",
    apiKey,
    timeoutSecs: saved.timeoutSecs == null ? "" : String(saved.timeoutSecs),
    maxOutputTokens: saved.maxOutputTokens == null ? "" : String(saved.maxOutputTokens),
    skillLibraryRoot: saved.skillLibraryRoot ?? "",
    internalTemplateRoot: saved.internalTemplateRoot ?? "",
    adapterPackageRoot: saved.adapterPackageRoot ?? "",
    localModelPath: saved.localModelPath ?? "",
    language: saved?.language === "en" ? "en" : "zh",
    supportsVision: saved.supportsVision,
    bigbearBindingId: saved.bigbearBindingId ?? "",
    bigbearModelId: saved.bigbearModelId ?? "",
    preferStandalone: Boolean(saved.preferStandalone),
    enableThinking: saved.enableThinking === null || saved.enableThinking === undefined
      ? ""
      : saved.enableThinking,
    thinkingEffort: saved.thinkingEffort ?? "",
  };
}


function modelKey(bindingId: string, modelId: string) {
  return `${bindingId}::${modelId}`;
}

function selectedBigBearModel(probe: BigBearProbeResult | null, saved: ShellConfigPublic | null) {
  if (!probe?.available) return null;
  return probe.models.find(model =>
    model.bindingId === saved?.bigbearBindingId && model.id === saved?.bigbearModelId
  ) ?? probe.models.find(model => model.isDefault) ?? probe.models[0] ?? null;
}

const THINKING_EFFORT_LABELS: Record<string, string> = {
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "很高",
  max: "最大",
};

export default function App() {
  const [saved, setSaved] = useState<ShellConfigPublic | null>(null);
  const [settings, setSettings] = useState<ShellConfigInput | null>(null);
  const [showSkillSettings, setShowSkillSettings] = useState(false);
  const [channels, setChannels] = useState<TextChannel[]>([]);
  const [targets, setTargets] = useState<OptimizeTarget[]>([]);
  const [targetId, setTargetId] = useState("");
  const [source, setSource] = useState("");
  const [resultText, setResultText] = useState("");
  const [busy, setBusy] = useState(false);
  const [jobId, setJobId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [legacyMethods, setLegacyMethods] = useState<SkillListItem[] | null>(null);
  const [showOptions, setShowOptions] = useState(false);
  const [legacyMethod, setLegacyMethod] = useState("");
  const [images, setImages] = useState<string[]>([]);
  const [bigbear, setBigbear] = useState<BigBearProbeResult | null>(null);
  const [streamStatus, setStreamStatus] = useState<string | null>(null);
  const running = useRef(false);
  const cancelled = useRef(false);
  const activeJobId = useRef<string | null>(null);
  const selected = targets.find(target => target.targetId === targetId);
  const legacyHost = targetId === "image/general" ? IMAGE_HOST : targetId === "literary/general" ? LITERARY_HOST : null;
  const savedServiceMatches = saved?.providerKind === settings?.providerKind
    && (saved?.baseUrl ?? "") === settings?.baseUrl
    && (saved?.adapterPackageRoot ?? "") === settings?.adapterPackageRoot;

  useEffect(() => {
    const unlistenStarted = listen<string>("optimize-started", event => {
      if (running.current) {
        setJobId(event.payload);
        activeJobId.current = event.payload;
      }
    });
    const unlistenStream = listen<OptimizeStreamEvent>("optimize-stream", event => {
      const payload = event.payload;
      if (!running.current || !activeJobId.current || payload.jobId !== activeJobId.current) {
        return;
      }
      if (payload.kind === "reset") {
        setResultText("");
        setStreamStatus(null);
        return;
      }
      if (payload.kind === "status") {
        setStreamStatus(payload.status ?? (payload.text || null));
        return;
      }
      if (payload.kind === "delta" && payload.text) {
        setResultText(current => current + payload.text);
      }
    });
    void Promise.all([
      api.loadConfig(),
      api.listTextChannels(),
      api.listOptimizeTargets(),
      api.probeBigBearGateway().catch(() => null),
    ])
      .then(([config, textChannels, choices, probe]) => {
        setSaved(config);
        setChannels(textChannels);
        setTargets(choices);
        setBigbear(probe);
        setTargetId(choices.find(choice => choice.targetId === "image/qwen-image-2.1" && choice.availability === "ready")?.targetId
          ?? choices.find(choice => choice.availability === "ready")?.targetId ?? "");
      })
      .catch(err => setError(api.errorMessage(err)));
    return () => {
      void unlistenStarted.then(dispose => dispose());
      void unlistenStream.then(dispose => dispose());
    };
  }, []);

  useEffect(() => {
    if (!showOptions || !legacyHost || legacyMethods !== null) return;
    let active = true;
    void api.listSkills(legacyHost).then(methods => {
      if (active) setLegacyMethods(methods);
    }).catch(err => {
      if (active) setError(api.errorMessage(err));
    });
    return () => { active = false; };
  }, [showOptions, legacyHost, legacyMethods]);

  async function saveSettings() {
    if (!settings) return;
    setError(null);
    try {
      setSaved(await api.saveConfig(settings));
      setTargets(await api.listOptimizeTargets());
      setSettings(null);
    } catch (err) {
      setError(api.errorMessage(err));
    }
  }

  async function onRun() {
    if (running.current || !selected || selected.availability !== "ready") return;
    if (!source.trim()) {
      setError("请先填写原始提示词。");
      return;
    }
    const bigbearReady = Boolean(bigbear?.available) && !saved?.preferStandalone;
    if (!saved?.providerKind && !bigbearReady) {
      setSettings(emptyConfig);
      return;
    }
    running.current = true;
    cancelled.current = false;
    activeJobId.current = null;
    setBusy(true);
    setCopied(false);
    setError(null);
    setStreamStatus(null);
    try {
      let next: string;
      if (legacyHost === IMAGE_HOST && (legacyMethod || images.length)) {
        next = (await api.optimizeImage({
          userText: source, methodId: legacyMethod || null, language: saved?.language === "en" ? "en" : "zh",
          imagePaths: images,
        })).text;
      } else if (legacyHost === LITERARY_HOST && legacyMethod) {
        next = (await api.optimizeLiterary({
          sourceText: source, creativeMethodId: legacyMethod, language: saved?.language === "en" ? "en" : "zh",
        })).text;
      } else {
        next = (await api.optimizePrompt({
          targetId, sourcePrompt: source, expectedMethodDigest: selected.methodDigest ?? undefined,
        })).optimizedPrompt;
      }
      if (!cancelled.current) {
        setResultText(next);
        setStreamStatus(null);
      }
    } catch (err) {
      if (!cancelled.current) setError(api.errorMessage(err));
    } finally {
      running.current = false;
      activeJobId.current = null;
      setBusy(false);
      setJobId(null);
    }
  }

  async function onCancel() {
    if (!jobId) return;
    cancelled.current = true;
    try {
      await api.cancelOptimize(jobId);
    } catch (err) {
      setError(api.errorMessage(err));
    }
  }

  async function onCopy() {
    try {
      await api.copyText(resultText);
      setCopied(true);
    } catch (err) {
      setError(api.errorMessage(err));
    }
  }

  async function chooseImages() {
    try {
      setImages(await api.pickImages());
    } catch (err) {
      setError(api.errorMessage(err));
    }
  }

  function selectTarget(next: string) {
    setTargetId(next);
    setShowOptions(false);
    setLegacyMethods(null);
    setLegacyMethod("");
    setImages([]);
  }

  return (
    <main className="shell">
      <header className="toolbar">
        <UiChromeSelect label="目标模型" labelLayout="inline" value={targetId}
          disabled={busy} onChange={event => selectTarget(event.target.value)}>
          <option value="" disabled>选择目标模型</option>
          {(["image", "video", "literary"] as const).map(kind => (
            <optgroup key={kind} label={{image:"图像", video:"视频", literary:"文学"}[kind]}>
              {targets.filter(target => target.kind === kind).map(target => (
                <option key={target.targetId} value={target.targetId}>
                  {target.label}{target.availability === "ready" ? "" : "（缺少 Skill）"}
                </option>
              ))}
            </optgroup>
          ))}
        </UiChromeSelect>
        {bigbear?.available && !saved?.preferStandalone ? (
          <>
            <UiChromeSelect
              label="文本模型"
              labelLayout="inline"
              value={(() => {
                const selected = selectedBigBearModel(bigbear, saved);
                return selected ? modelKey(selected.bindingId, selected.id) : "";
              })()}
              disabled={busy}
              onChange={event => {
                const model = bigbear.models.find(item => modelKey(item.bindingId, item.id) === event.target.value);
                if (!model || !saved) return;
                const next = publicToInput(saved, "");
                next.providerKind = "bigbear_gateway";
                next.preferStandalone = false;
                next.bigbearBindingId = model.bindingId;
                next.bigbearModelId = model.id;
                next.model = model.displayName;
                next.supportsVision = model.supportsVision;
                next.baseUrl = "";
                next.apiKey = "";
                const cap = model.thinking;
                if (!cap?.supported) {
                  next.enableThinking = "";
                  next.thinkingEffort = "";
                } else if (next.enableThinking === "" && cap.defaultEnabled !== undefined && cap.defaultEnabled !== null) {
                  next.enableThinking = cap.defaultEnabled;
                }
                if (cap?.effort?.levels?.length) {
                  if (!cap.effort.levels.includes(next.thinkingEffort)) {
                    next.thinkingEffort = cap.effort.defaultLevel ?? "";
                  }
                } else {
                  next.thinkingEffort = "";
                }
                void api.saveConfig(next).then(setSaved).catch(err => setError(api.errorMessage(err)));
              }}
            >
              <option value="" disabled>选择文本模型</option>
              {bigbear.models.map(model => (
                <option key={modelKey(model.bindingId, model.id)} value={modelKey(model.bindingId, model.id)}>
                  {model.displayName}{model.isDefault ? "（默认）" : ""}{model.accountName ? ` · ${model.accountName}` : ""}
                </option>
              ))}
            </UiChromeSelect>
            {(() => {
              const selected = selectedBigBearModel(bigbear, saved);
              const cap = selected?.thinking;
              if (!cap?.supported && !(cap?.effort?.levels?.length)) return null;
              const levels = cap?.effort?.levels ?? [];
              const hasSwitch = cap?.supported === true;
              const enabled = saved?.enableThinking;
              const effortValue = levels.includes(saved?.thinkingEffort ?? "")
                ? (saved?.thinkingEffort ?? "")
                : "";
              const choiceValue = hasSwitch && enabled === false
                ? "off"
                : effortValue
                  ? `effort:${effortValue}`
                  : levels.length
                    ? "default"
                    : "on";
              return (
                <UiChromeSelect
                  label="思考"
                  labelLayout="inline"
                  value={choiceValue}
                  disabled={busy}
                  onChange={event => {
                    if (!saved) return;
                    const next = publicToInput(saved, "");
                    const value = event.target.value;
                    if (value === "off") {
                      next.enableThinking = false;
                    } else if (value === "on") {
                      next.enableThinking = true;
                    } else if (value === "default") {
                      next.enableThinking = hasSwitch ? true : "";
                      next.thinkingEffort = "";
                    } else if (value.startsWith("effort:")) {
                      next.enableThinking = hasSwitch ? true : "";
                      next.thinkingEffort = value.slice("effort:".length);
                    }
                    void api.saveConfig(next).then(setSaved).catch(err => setError(api.errorMessage(err)));
                  }}
                >
                  {hasSwitch ? <option value="off">关闭思考</option> : null}
                  {levels.length === 0 ? <option value="on">开启思考</option> : null}
                  {levels.length > 0 ? <option value="default">默认强度</option> : null}
                  {levels.map(level => (
                    <option key={level} value={`effort:${level}`}>
                      {THINKING_EFFORT_LABELS[level] ?? level}
                    </option>
                  ))}
                </UiChromeSelect>
              );
            })()}
          </>
        ) : null}
        <div className="toolbar-actions">
          {bigbear?.available && !saved?.preferStandalone ? (
            <span className="service-status" title={bigbear.baseUrl}>已连比格熊</span>
          ) : saved?.providerKind ? (
            <span className="service-status">独立配置</span>
          ) : null}
          {streamStatus && busy ? <span className="service-status">{streamStatus}</span> : null}
          <Btn type="button" variant="secondary" disabled={busy}
            onClick={() => { setShowSkillSettings(false); setSettings(saved ? publicToInput(saved, "") : emptyConfig); }}>
            设置
          </Btn>
          {busy ? (
            <Btn type="button" variant="secondary" disabled={!jobId} onClick={() => void onCancel()}>取消</Btn>
          ) : (
            <Btn type="button" variant="ai" disabled={selected?.availability !== "ready"}
              onClick={() => void onRun()}>优化提示词</Btn>
          )}
        </div>
      </header>
      {selected && selected.availability !== "ready" && (
        <div className="banner toolbar-actions">
          <span>此目标缺少 Skill。</span>
          <Btn type="button" variant="secondary" onClick={() => {
            setShowSkillSettings(true);
            setSettings(saved ? publicToInput(saved, "") : emptyConfig);
          }}>检查 Skill 更新</Btn>
        </div>
      )}
      {error && !settings && <div className="banner error" role="alert">{error}</div>}
      {legacyHost && (
        <div className="prompt-options">
          <Btn type="button" variant="ghost" size="compact"
            aria-expanded={showOptions}
            onClick={() => setShowOptions(open => !open)}>
            其他选项
            <span aria-hidden className="prompt-options-chevron" />
          </Btn>
          <div className="prompt-options-fields" hidden={!showOptions}>
            <UiChromeSelect label="写法 Skill" controlSize="form" labelLayout="inline" disabled={busy} value={legacyMethod}
              onChange={event => setLegacyMethod(event.target.value)}>
              <option value="">默认写法</option>
              {legacyMethods?.map(method => <option key={method.stableId} value={method.stableId}>
                {method.displayName || method.name}
              </option>)}
            </UiChromeSelect>
            {legacyHost === IMAGE_HOST && <Btn type="button" variant="secondary" disabled={busy}
              style={{ height: UI_FORM_CONTROL_STYLE.height }}
              onClick={() => void chooseImages()}>{images.length ? `参考图（${images.length}）` : "选择参考图"}</Btn>}
          </div>
        </div>
      )}
      <div className="panes">
        <section className="pane">
          <label className="pane-heading" htmlFor="prompt-source">原始提示词</label>
          <div className="ui-edge-resize-shell__body prompt-editor">
            <textarea id="prompt-source" className="ui-edit-textarea" value={source}
              onChange={event => setSource(event.target.value)} spellCheck={false} />
          </div>
        </section>
        <section className="pane" aria-busy={busy}>
          <div className="pane-heading">
            <label htmlFor="prompt-result">优化后的提示词</label>
            <Btn type="button" variant="secondary" disabled={!resultText.trim()}
              onClick={() => void onCopy()}>{copied ? "已复制" : "复制"}</Btn>
          </div>
          <div className="ui-edge-resize-shell__body prompt-editor">
            <textarea id="prompt-result" className="ui-edit-textarea" value={resultText}
              onChange={event => { setResultText(event.target.value); setCopied(false); }}
              spellCheck={false} />
          </div>
        </section>
      </div>
      {settings && (
        <SettingsDialog config={settings} channels={channels}
          savedModels={savedServiceMatches ? saved?.savedModels ?? [] : []}
          hasApiKey={Boolean(savedServiceMatches && saved?.hasApiKey)}
          bigbear={bigbear}
          onBigbearChange={setBigbear}
          error={error}
          checkSkillsOnOpen={showSkillSettings}
          onSkillsChanged={async () => setTargets(await api.listOptimizeTargets())}
          onChange={setSettings} onSave={() => void saveSettings()}
          onClose={() => { setSettings(null); setError(null); }} />
      )}
    </main>
  );
}
