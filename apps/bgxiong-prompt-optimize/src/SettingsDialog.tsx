/**
 * Model BaseURL / Key / timeout / paths / official maxOutputTokens live here,
 * not on the main two-pane surface.
 */
import { useState, type ChangeEvent, type FormEvent } from "react";
import * as api from "./api";
import { Btn, UiChromeSelect } from "./uiChrome";
import type { BigBearProbeResult, ShellConfigInput, SkillCandidate, TextChannel } from "./types";

type SettingsDialogProps = {
  config: ShellConfigInput;
  channels: TextChannel[];
  hasApiKey: boolean;
  savedModels: string[];
  bigbear: BigBearProbeResult | null;
  onBigbearChange: (next: BigBearProbeResult | null) => void;
  error: string | null;
  checkSkillsOnOpen: boolean;
  onSkillsChanged: () => Promise<void>;
  onChange: (next: ShellConfigInput) => void;
  onSave: () => void;
  onClose: () => void;
};

export default function SettingsDialog({
  config,
  channels,
  hasApiKey,
  savedModels,
  bigbear,
  onBigbearChange,
  error,
  checkSkillsOnOpen,
  onSkillsChanged,
  onChange,
  onSave,
  onClose,
}: SettingsDialogProps) {
  const [addModel, setAddModel] = useState(false);
  const [candidates, setCandidates] = useState<SkillCandidate[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [skillError, setSkillError] = useState<string | null>(null);
  const [probing, setProbing] = useState(false);
  const selectedChannel = channels.find(channel => channel.providerKind === config.providerKind);
  const isBigbear = selectedChannel?.group === "bigbear" || config.providerKind === "bigbear_gateway";
  const isLocal = selectedChannel?.group === "local";
  const modelChoice = isLocal ? config.localModelPath : config.model;
  const customModel = !isBigbear && (addModel || (modelChoice !== "" && !savedModels.includes(modelChoice)));
  const bigbearModelValue = config.bigbearBindingId && config.bigbearModelId
    ? `${config.bigbearBindingId}::${config.bigbearModelId}`
    : "";

  async function checkSkills() {
    setChecking(true);
    setSkillError(null);
    try {
      setCandidates(await api.checkPromptSkills());
      await onSkillsChanged();
    } catch (err) {
      setSkillError(api.errorMessage(err));
    } finally {
      setChecking(false);
    }
  }

  async function installSkill(candidate: SkillCandidate) {
    setChecking(true);
    setSkillError(null);
    try {
      await api.installPromptSkill(candidate.candidateId, candidate.needsConfirm);
      setCandidates(current => current?.filter(item => item.candidateId !== candidate.candidateId) ?? []);
      await onSkillsChanged();
    } catch (err) {
      setSkillError(api.errorMessage(err));
    } finally {
      setChecking(false);
    }
  }

  async function refreshBigbear() {
    setProbing(true);
    setSkillError(null);
    try {
      const probe = await api.probeBigBearGateway();
      onBigbearChange(probe);
      if (probe.available) {
        const selected = probe.models.find(model =>
          model.bindingId === config.bigbearBindingId && model.id === config.bigbearModelId
        ) ?? probe.models.find(model => model.isDefault) ?? probe.models[0];
        if (selected) {
          patch({
            providerKind: "bigbear_gateway",
            preferStandalone: false,
            bigbearBindingId: selected.bindingId,
            bigbearModelId: selected.id,
            model: selected.displayName,
            baseUrl: "",
            apiKey: "",
            supportsVision: selected.supportsVision,
          });
        }
      }
    } catch (err) {
      setSkillError(api.errorMessage(err));
    } finally {
      setProbing(false);
    }
  }

  function patch(partial: Partial<ShellConfigInput>) {
    onChange({ ...config, ...partial });
  }

  function changeModel(value: string) {
    patch(isLocal ? { localModelPath: value } : { model: value });
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    onSave();
  }

  return (
    <div className="settings-backdrop" role="presentation" onClick={onClose}>
      <form
        className="settings-dialog"
        role="dialog"
        aria-labelledby="settings-title"
        onClick={(event) => event.stopPropagation()}
        onSubmit={handleSubmit}
      >
        <h2 id="settings-title">设置</h2>
        {checkSkillsOnOpen && skillUpdates()}
        <div className="settings-fields">
          <UiChromeSelect
            label="文本服务"
            labelLayout="inline"
            value={config.providerKind}
            onChange={(event: ChangeEvent<HTMLSelectElement>) => {
              setAddModel(false);
              const nextKind = event.target.value;
              if (nextKind === "bigbear_gateway") {
                patch({
                  providerKind: nextKind,
                  preferStandalone: false,
                  model: "",
                  localModelPath: "",
                  baseUrl: "",
                  apiKey: "",
                  maxOutputTokens: "",
                });
                void refreshBigbear();
                return;
              }
              patch({
                providerKind: nextKind,
                preferStandalone: true,
                model: "",
                localModelPath: "",
                baseUrl: "",
                apiKey: "",
                maxOutputTokens: "",
                bigbearBindingId: "",
                bigbearModelId: "",
              });
            }}
          >
            <option value=""> </option>
            {channels.map((item) => (
              <option key={item.providerKind} value={item.providerKind}>
                {item.label}
              </option>
            ))}
          </UiChromeSelect>
          {isBigbear && (
            <>
              <div className="settings-field">
                <span>比格熊状态</span>
                <div className="toolbar-actions">
                  <span>{bigbear?.available ? "在线" : (bigbear?.reason || "未连接")}</span>
                  <Btn type="button" variant="secondary" disabled={probing} onClick={() => void refreshBigbear()}>
                    {probing ? "刷新中…" : "刷新模型"}
                  </Btn>
                </div>
              </div>
              <UiChromeSelect label="文本模型" labelLayout="inline"
                value={bigbearModelValue}
                onChange={event => {
                  const option = event.target.value;
                  const model = bigbear?.models.find(item => `${item.bindingId}::${item.id}` === option);
                  if (!model) return;
                  const cap = model.thinking;
                  patch({
                    providerKind: "bigbear_gateway",
                    preferStandalone: false,
                    bigbearBindingId: model.bindingId,
                    bigbearModelId: model.id,
                    model: model.displayName,
                    supportsVision: model.supportsVision,
                    baseUrl: "",
                    apiKey: "",
                    enableThinking: cap?.supported
                      ? (cap.defaultEnabled ?? "")
                      : "",
                    thinkingEffort: cap?.effort?.defaultLevel ?? "",
                  });
                }}>
                <option value="" disabled>选择文本模型</option>
                {(bigbear?.models ?? []).map(model => (
                  <option key={`${model.bindingId}::${model.id}`} value={`${model.bindingId}::${model.id}`}>
                    {model.displayName}{model.isDefault ? "（默认）" : ""}{model.accountName ? ` · ${model.accountName}` : ""}
                  </option>
                ))}
              </UiChromeSelect>
              {(() => {
                const model = bigbear?.models.find(item => `${item.bindingId}::${item.id}` === bigbearModelValue);
                const cap = model?.thinking;
                if (!cap?.supported && !(cap?.effort?.levels?.length)) return null;
                const levels = cap?.effort?.levels ?? [];
                const hasSwitch = cap?.supported === true;
                const enabled = config.enableThinking;
                const effortValue = levels.includes(config.thinkingEffort) ? config.thinkingEffort : "";
                const choiceValue = hasSwitch && enabled === false
                  ? "off"
                  : effortValue
                    ? `effort:${effortValue}`
                    : levels.length
                      ? "default"
                      : "on";
                return (
                  <UiChromeSelect label="思考" labelLayout="inline" value={choiceValue}
                    onChange={event => {
                      const value = event.target.value;
                      if (value === "off") patch({ enableThinking: false });
                      else if (value === "on") patch({ enableThinking: true });
                      else if (value === "default") patch({ enableThinking: hasSwitch ? true : "", thinkingEffort: "" });
                      else if (value.startsWith("effort:")) {
                        patch({
                          enableThinking: hasSwitch ? true : "",
                          thinkingEffort: value.slice("effort:".length),
                        });
                      }
                    }}>
                    {hasSwitch ? <option value="off">关闭思考</option> : null}
                    {levels.length === 0 ? <option value="on">开启思考</option> : null}
                    {levels.length > 0 ? <option value="default">默认强度</option> : null}
                    {levels.map(level => (
                      <option key={level} value={`effort:${level}`}>{level}</option>
                    ))}
                  </UiChromeSelect>
                );
              })()}
            </>
          )}
          {selectedChannel && !isBigbear && (
            <>
              <UiChromeSelect label="文本模型" labelLayout="inline"
                value={customModel ? "new" : modelChoice ? "model:" + modelChoice : ""}
                onChange={event => {
                  const option = event.target.value;
                  setAddModel(option === "new");
                  changeModel(option.startsWith("model:") ? option.slice(6) : "");
                }}>
                <option value="" disabled>选择文本模型</option>
                {savedModels.map(model => <option key={model} value={"model:" + model}>
                  {isLocal ? model.split(/[\\/]/).at(-1) || model : model}
                </option>)}
                <option value="new">{isLocal ? "输入模型路径…" : "输入模型名称…"}</option>
              </UiChromeSelect>
              {customModel && <label className="settings-field">
                <span>{isLocal ? "模型路径" : "模型名称"}</span>
                <input value={modelChoice} onChange={event => changeModel(event.target.value)} />
              </label>}
            </>
          )}
          {selectedChannel?.needsBaseUrl && !isBigbear && (
            <>
              <label className="settings-field">
                <span>接口地址</span>
                <input
                  value={config.baseUrl}
                  onChange={(event) => patch({ baseUrl: event.target.value })}
                />
              </label>
              <label className="settings-field">
                <span>API 密钥</span>
                <input
                  type="password"
                  autoComplete="off"
                  placeholder={hasApiKey ? "已保存" : undefined}
                  value={config.apiKey}
                  onChange={(event) => patch({ apiKey: event.target.value })}
                />
              </label>
            </>
          )}
          <label className="settings-field">
            <span>超时秒数</span>
            <input
              inputMode="numeric"
              value={config.timeoutSecs}
              onChange={(event) => patch({ timeoutSecs: event.target.value })}
            />
          </label>
          <label className="settings-field">
            <span>最大输出</span>
            <input
              inputMode="numeric"
              value={config.maxOutputTokens}
              onChange={(event) => patch({ maxOutputTokens: event.target.value })}
            />
          </label>
          <label className="settings-field">
            <span>适配包目录</span>
            <input
              value={config.adapterPackageRoot}
              onChange={(event) => patch({ adapterPackageRoot: event.target.value })}
            />
          </label>
          <label className="settings-field">
            <span>技能库目录</span>
            <input
              value={config.skillLibraryRoot}
              onChange={(event) => patch({ skillLibraryRoot: event.target.value })}
            />
          </label>
          <label className="settings-field">
            <span>模板目录</span>
            <input
              value={config.internalTemplateRoot}
              onChange={(event) => patch({ internalTemplateRoot: event.target.value })}
            />
          </label>
          <UiChromeSelect
            label="输出语言"
            labelLayout="inline"
            value={config.language}
            onChange={(event: ChangeEvent<HTMLSelectElement>) =>
              patch({ language: event.target.value === "en" ? "en" : "zh" })
            }
          >
            <option value="zh">中文</option>
            <option value="en">英文</option>
          </UiChromeSelect>
          <label className="settings-field">
            <span>支持看图</span>
            <input
              type="checkbox"
              checked={config.supportsVision}
              onChange={(event) => patch({ supportsVision: event.target.checked })}
            />
          </label>
        </div>
        {error && <div className="banner error" role="alert">{error}</div>}
        {!checkSkillsOnOpen && skillUpdates()}
        <div className="settings-actions">
          <Btn type="button" variant="secondary" onClick={onClose}>
            关闭
          </Btn>
          <Btn type="submit" variant="primary">
            保存
          </Btn>
        </div>
      </form>
    </div>
  );

  function skillUpdates() {
    return (
      <section aria-label="Skill 更新">
        <Btn type="button" variant="secondary" disabled={checking} onClick={() => void checkSkills()}>
          {checking ? "正在检查…" : "检查 Skill 更新"}
        </Btn>
        {skillError && <div className="banner error" role="alert">{skillError}</div>}
        {candidates?.length === 0 && !checking && <div role="status">没有可安装的更新</div>}
        {candidates?.map(candidate => (
          <div className="toolbar-actions" key={candidate.candidateId}>
            <span>{candidate.displayName} · {candidate.version}</span>
            <Btn type="button" variant="secondary" disabled={checking}
              onClick={() => void installSkill(candidate)}>{candidate.needsConfirm ? "安装" : "更新"}</Btn>
          </div>
        ))}
      </section>
    );
  }
}
