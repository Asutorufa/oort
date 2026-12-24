import { AnimatePresence, motion } from "motion/react";
import { useState } from "react";
import { createPortal } from "react-dom";
import type { CatalogVendors } from "../../api/modelCatalog";
import type { Vendor } from "../../api/types";
import { isBuiltin, VENDOR_PRESETS } from "../../api/vendorCatalog";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { useI18n } from "../../i18n";
import { spring } from "../../lib/motion";
import { VendorDialog } from "./VendorDialog";
import { popularVendors } from "./vendorSearch";

/** The vendor of a provider: the built-in ones, and a tile that opens everything models.dev lists. */
export function VendorPicker({ value, name, locked, catalog, onCatalog, onPick }: {
  value: Vendor;
  /** What to call `value` when it is not built in. */
  name: string;
  /** Saved providers keep their vendor. */
  locked: boolean;
  catalog: CatalogVendors | null;
  onCatalog: (c: CatalogVendors) => void;
  onPick: (v: Vendor) => void;
}) {
  const { t, fmt } = useI18n();
  const [open, setOpen] = useState(false);
  const other = !isBuiltin(value);
  const ring = <motion.span layoutId="kind-tile-active" className="kind-tile-ring" transition={spring} />;

  return (
    <>
      <div className="kind-tiles vendor-grid" role="group" aria-label={t("prov.kinds")}>
        {VENDOR_PRESETS.map((v) => {
          const on = value === v.id;
          return (
            <button
              key={v.id}
              type="button"
              aria-pressed={on}
              disabled={locked && !on}
              className={`kind-tile ${on ? "on" : ""}`}
              onClick={() => onPick(v.id)}
              title={locked && !on ? t("prov.kindLocked") : undefined}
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
        {(other || !locked) && (
          <button type="button" className={`kind-tile ${other ? "on" : ""}`} aria-pressed={other} aria-haspopup={locked ? undefined : "dialog"} onClick={() => !locked && setOpen(true)}>
            {other && ring}
            <span className="kind-tile-icon vendor-more-icons">
              {other ? <ProviderIcon vendor={value} size={20} /> : popularVendors(catalog?.vendors ?? []).slice(0, 4).map((v) => <ProviderIcon key={v.id} vendor={v.id} size={16} />)}
            </span>
            <span className="kind-tile-name">{other ? name : t("cat.more")}</span>
            <span className="kind-tile-sub">{other ? (locked ? null : t("cat.change")) : catalog && t("cat.count", { count: fmt.number(catalog.vendors.length) })}</span>
          </button>
        )}
      </div>
      {createPortal(
        <AnimatePresence>
          {open && (
            <VendorDialog
              value={value}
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
