import { useState } from "react";
import { errorText } from "../../api";
import { modelCatalog, type CatalogVendor, type CatalogVendors } from "../../api/modelCatalog";
import type { Vendor } from "../../api/types";
import { RefreshIcon, SearchIcon, Spinner } from "../../brand/Icons";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { Modal } from "../../components/common";
import { useI18n } from "../../i18n";
import { hostOf, popularVendors, searchVendors } from "./vendorSearch";

/** Every vendor of the catalog: the well-known ones first, the rest by name, or what was searched for. */
export function VendorDialog({ value, catalog, onCatalog, onPick, onClose }: {
  value: Vendor;
  catalog: CatalogVendors | null;
  onCatalog: (c: CatalogVendors) => void;
  onPick: (v: Vendor) => void;
  onClose: () => void;
}) {
  const { t, fmt } = useI18n();
  const [query, setQuery] = useState("");
  const [state, setState] = useState<"idle" | "loading" | { error: string }>("idle");
  const all = catalog?.vendors ?? [];
  const searching = query.trim() !== "";
  const found = searchVendors(all, query);

  const refresh = async () => {
    setState("loading");
    try {
      onCatalog(await modelCatalog.refresh());
      setState("idle");
    } catch (e) {
      setState({ error: errorText(e) });
    }
  };

  const rows = (vendors: CatalogVendor[]) => (
    <div className="vendor-rows">
      {vendors.map((v) => (
        <button key={v.id} type="button" className={`vendor-row ${v.id === value ? "on" : ""}`} aria-pressed={v.id === value} onClick={() => onPick(v.id)}>
          <span className="vendor-row-logo">
            <ProviderIcon vendor={v.id} size={18} />
          </span>
          <span className="vendor-row-text">
            <span className="vendor-row-name">{v.name}</span>
            <span className="vendor-row-host">{hostOf(v.base_url)}</span>
          </span>
        </button>
      ))}
    </div>
  );

  return (
    <Modal title={t("cat.pick")} size="lg" onClose={onClose}>
      <div className="vendor-search">
        <SearchIcon size={16} />
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            // Not while an IME is composing.
            if (e.key === "Enter" && !e.nativeEvent.isComposing && searching && found[0]) onPick(found[0].id);
          }}
          placeholder={t("cat.search")}
          aria-label={t("cat.search")}
        />
      </div>
      {/* A new search starts at its best match. */}
      <div className="vendor-list" key={query}>
        {searching ? (
          found.length ? rows(found) : <p className="vendor-none">{t("cat.none", { query: query.trim() })}</p>
        ) : (
          <>
            <h4>{t("cat.popular")}</h4>
            {rows(popularVendors(all))}
            <h4>{t("cat.all")}</h4>
            {rows(all)}
          </>
        )}
      </div>
      <div className="vendor-foot">
        <span className={typeof state === "object" ? "error-text" : undefined}>
          {typeof state === "object" ? t("cat.refreshFailed", { error: state.error }) : catalog?.checked_at ? t("cat.updated", { when: fmt.relative(catalog.checked_at) }) : t("cat.bundled")}
        </span>
        {catalog?.online && (
          <button type="button" className="btn ghost small" disabled={state === "loading"} onClick={refresh}>
            {state === "loading" ? <Spinner size={13} /> : <RefreshIcon size={13} />}
            {t("cat.refresh")}
          </button>
        )}
      </div>
    </Modal>
  );
}
