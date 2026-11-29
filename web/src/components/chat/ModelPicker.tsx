import { useCallback, useRef, useState } from "react";
import type { Provider } from "../../api/types";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { useT } from "../../i18n";
import { ChevronDown } from "../../brand/Icons";
import { Popover } from "../ui";

/** A composer button showing the model (or provider); opens a popover to change either. */
const vendorOf = (p: Provider) => (p.kind === "mock" ? "mock" : p.vendor);

export function ModelPicker({
  providers,
  provider,
  model,
  onProvider,
  onModel,
}: {
  providers: Provider[];
  provider: Provider | undefined;
  model: string;
  onProvider: (id: string) => void;
  onModel: (m: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const shownModel = model.trim() || provider?.default_model || "";
  const t = useT();

  return (
    <>
      <button
        ref={button}
        type="button"
        className="tool-btn model-btn"
        title={[provider?.name, shownModel].filter(Boolean).join(" · ") || t("picker.choose")}
        onClick={() => setOpen(!open)}
        aria-haspopup="dialog"
        aria-expanded={open}
      >
        {provider ? <ProviderIcon vendor={vendorOf(provider)} size={14} /> : <span className="picker-dot" />}
        <span className="model-btn-name">{shownModel || provider?.name || t("picker.choose")}</span>
        <ChevronDown size={12} />
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" align="end" role="dialog" className="picker-pop">
          <div className="picker-label">{t("picker.provider")}</div>
          <ul>
            {providers.map((p) => (
              <li key={p.id}>
                <button
                  className={`picker-item ${p.id === provider?.id ? "on" : ""}`}
                  onClick={() => {
                    onProvider(p.id);
                    onModel("");
                  }}
                >
                  <span className="picker-logo">
                    <ProviderIcon vendor={vendorOf(p)} />
                  </span>
                  <span className="picker-name">{p.name}</span>
                  <span className="muted">{p.default_model || p.kind}</span>
                  {p.id === provider?.id && <span className="check-mark">✓</span>}
                </button>
              </li>
            ))}
          </ul>
          <div className="picker-label">{t("picker.model")}</div>
          <input
            value={model}
            placeholder={provider?.default_model ? t("picker.defaultModel", { model: provider.default_model }) : t("picker.modelName")}
            onChange={(e) => onModel(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && setOpen(false)}
          />
      </Popover>
    </>
  );
}
