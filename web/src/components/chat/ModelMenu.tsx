import { useRef, type ReactNode } from "react";
import { ChevronDown } from "../../brand/Icons";
import { useT } from "../../i18n";
import { PickList, Popover, SegmentedControl, type PickItem, type Segment } from "../ui";

/** The thinking levels under the models. */
export interface ModelLevels {
  label: string;
  value: string;
  options: Segment<string>[];
  onChange: (v: string) => void;
  /** Shown beside the model on the button; unset while the level is the default. */
  badge?: string;
  /** What the default resolves to. */
  note?: string;
}

/**
 * The composer's one model control: a button with the model's name, and a popover with the
 * models, their source (`side`: providers and external agents) and the thinking level.
 */
export function ModelMenu({ open, onOpen, icon, label, title, side, source, heading, items, loading, value, onPick, custom, note, levels }: {
  open: boolean;
  onOpen: (open: boolean) => void;
  icon: ReactNode;
  label: string;
  title: string;
  side?: ReactNode;
  /** Where the models come from: another one slides its models in. */
  source?: string;
  heading?: string;
  items: PickItem[];
  /** More models are on their way. */
  loading?: boolean;
  value: string | undefined;
  onPick: (value: string) => void;
  /** Any model id may be typed in. */
  custom?: boolean;
  note?: string;
  levels?: ModelLevels;
}) {
  const t = useT();
  const trigger = useRef<HTMLButtonElement>(null);

  const close = () => {
    onOpen(false);
    trigger.current?.focus();
  };
  const pick = (v: string) => {
    if (v !== value) onPick(v);
    close();
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={`select-trigger tool dock-model-pick ${open ? "open" : ""}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${t("picker.model")}: ${[label, levels?.badge].filter(Boolean).join(" · ")}`}
        title={title}
        onClick={() => (open ? close() : onOpen(true))}
      >
        <span className="select-icon">{icon}</span>
        <span className="select-value">{label}</span>
        {levels?.badge && <span className="dock-level">{levels.badge}</span>}
        <span className="select-chev">
          <ChevronDown size={12} />
        </span>
      </button>
      <Popover anchor={trigger} open={open} onClose={close} placement="top" align="end" role="dialog" className={`model-pop ${side ? "with-side" : ""}`}>
        <div className="model-pop-body">
          {side && <div className="model-pop-side">{side}</div>}
          <div className="model-pop-main">
            <PickList
              label={t("picker.model")}
              placeholder={t(custom ? "picker.customModelPlaceholder" : "picker.filter")}
              items={items}
              value={value}
              onPick={pick}
              source={source}
              heading={heading}
              loading={loading}
              custom={custom}
              note={note}
            />
          </div>
        </div>
        {levels && (
          <div className="model-pop-levels">
            <div className="model-pop-levels-head">
              <span>{levels.label}</span>
              {levels.note && <span className="model-pop-levels-note">{levels.note}</span>}
            </div>
            <SegmentedControl full size="sm" ariaLabel={levels.label} value={levels.value} options={levels.options} onChange={levels.onChange} />
          </div>
        )}
      </Popover>
    </>
  );
}
