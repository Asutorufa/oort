import { AnimatePresence, motion } from "motion/react";
import { useMemo, useState } from "react";
import { createPortal } from "react-dom";
import type { CatalogVendors } from "../../api/modelCatalog";
import type { Vendor } from "../../api/types";
import { VENDOR_PRESETS } from "../../api/vendorCatalog";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { useI18n } from "../../i18n";
import { spring } from "../../lib/motion";
import { VendorDialog } from "./VendorDialog";
import { isPinned, vendorEntries } from "./vendorSearch";

/** The vendor of a new provider: the most used ones, and a tile that opens all others. */
export function VendorPicker({ value, name, catalog, onCatalog, onPick }: {
  value: Vendor;
  /** What to call `value` when it has no tile. */
  name: string;
  catalog: CatalogVendors | null;
  onCatalog: (c: CatalogVendors) => void;
  onPick: (v: Vendor) => void;
}) {
  const { t, fmt } = useI18n();
  const [open, setOpen] = useState(false);
  const other = !isPinned(value);
  const entries = useMemo(() => vendorEntries(VENDOR_PRESETS, catalog?.vendors ?? []), [catalog]);
  const others = entries.filter((v) => !isPinned(v.id));
  const ring = <motion.span layoutId="kind-tile-active" className="kind-tile-ring" transition={spring} />;

  return (
    <>
      <div className="kind-tiles vendor-grid" role="group" aria-label={t("prov.kinds")}>
        {VENDOR_PRESETS.filter((v) => isPinned(v.id)).map((v) => {
          const on = value === v.id;
          return (
            <button
              key={v.id}
              type="button"
              aria-pressed={on}
              className={`kind-tile ${on ? "on" : ""}`}
              onClick={() => onPick(v.id)}
            >
              {on && ring}
              <span className="kind-tile-icon">
                <ProviderIcon vendor={v.id} size={20} />
              </span>
              <span className="kind-tile-name">{v.name}</span>
              <span className="kind-tile-sub">{v.sub}</span>
            </button>
          );
        })}
        {/* The chosen one takes the tile's place, so the choice is always seen among the others. */}
        <button type="button" className={`kind-tile ${other ? "on" : ""}`} aria-pressed={other} aria-haspopup="dialog" onClick={() => setOpen(true)}>
          {other && ring}
          <span className="kind-tile-icon vendor-more-icons">
            {other ? <ProviderIcon vendor={value} size={20} /> : others.slice(0, 4).map((v) => <ProviderIcon key={v.id} vendor={v.id} size={16} />)}
          </span>
          <span className="kind-tile-name">{other ? name : t("cat.more")}</span>
          <span className="kind-tile-sub">{other ? t("cat.change") : catalog && t("cat.count", { count: fmt.number(others.length) })}</span>
        </button>
      </div>
      {createPortal(
        <AnimatePresence>
          {open && (
            <VendorDialog
              value={value}
              entries={entries}
              catalog={catalog}
              onCatalog={onCatalog}
              onClose={() => setOpen(false)}
              onPick={(v) => {
                onPick(v);
                setOpen(false);
              }}
            />
          )}
        </AnimatePresence>,
        document.body,
      )}
    </>
  );
}
