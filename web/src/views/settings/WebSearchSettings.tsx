// Settings → Web search (#262): the backend of the built-in `web_search` tool that every
// model can use (DuckDuckGo needs no key; Tavily and Brave need one; SearXNG its URL).
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, webSearchSettings, type WebSearchInput, type WebSearchProvider } from "../../api";
import { CheckIcon, AlertIcon, Spinner } from "../../brand/Icons";
import { SecretInput } from "../../components/forms";
import { useToast } from "../../components/common/Toast";
import { Collapse, Select } from "../../components/ui";
import { useResource } from "../../hooks/useResource";
import { useI18n } from "../../i18n";
import { fade } from "../../lib/motion";
import { Row } from "./Row";

const PROVIDERS: WebSearchProvider[] = ["auto", "duckduckgo", "tavily", "brave", "searxng", "disabled"];
const KEY_ENV: Partial<Record<WebSearchProvider, string>> = { tavily: "TAVILY_API_KEY", brave: "BRAVE_SEARCH_API_KEY" };

type TestState = null | "running" | { ok: boolean; text: string };

export function WebSearchSettingsSection() {
  const { t } = useI18n();
  const toast = useToast();
  const { data, reload } = useResource(() => webSearchSettings.get());
  const [provider, setProvider] = useState<WebSearchProvider>("auto");
  const [apiKey, setApiKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [saving, setSaving] = useState(false);
  const [test, setTest] = useState<TestState>(null);

  useEffect(() => {
    if (!data) return;
    setProvider(data.provider);
    setApiKey("");
    setBaseUrl(data.base_url ?? "");
  }, [data]);

  const needsKey = provider === "tavily" || provider === "brave";
  const needsUrl = provider === "searxng";
  const input = (): WebSearchInput => ({ provider, ...(needsKey && apiKey ? { api_key: apiKey } : {}), base_url: baseUrl });
  const dirty = !!data && (provider !== data.provider || apiKey !== "" || baseUrl !== (data.base_url ?? ""));

  const save = async () => {
    setSaving(true);
    try {
      await webSearchSettings.update(input());
      await reload();
      toast(t("websearch.saved"));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setSaving(false);
    }
  };
  const runTest = async () => {
    setTest("running");
    try {
      const r = await webSearchSettings.test(input());
      setTest(r.ok ? { ok: true, text: t("websearch.testOk", { backend: r.backend ?? "", count: r.results }) } : { ok: false, text: r.error ?? t("websearch.testFailed") });
    } catch (e) {
      setTest({ ok: false, text: errorText(e) });
    }
  };

  return (
    <section className="voice-section" aria-labelledby="websearch-heading">
      <div className="voice-section-head" id="websearch-heading">
        {t("websearch.heading")}
      </div>
      <Row title={t("websearch.provider")} hint={t(`websearch.hint.${provider}`)}>
        <Select<WebSearchProvider>
          ariaLabel={t("websearch.provider")}
          className="voice-select"
          value={provider}
          disabled={!data}
          onChange={(p) => {
            setProvider(p);
            setTest(null);
          }}
          options={PROVIDERS.map((p) => ({ value: p, label: t(`websearch.provider.${p}`) }))}
        />
      </Row>
      <Collapse open={needsKey}>
        <Row title={t("websearch.apiKey")} hint={t("websearch.apiKey.desc", { env: KEY_ENV[provider] ?? "API_KEY" })}>
          <div className="voice-input">
            <SecretInput current={data?.api_key} source={data?.api_key_source} value={apiKey} onChange={setApiKey} envName={KEY_ENV[provider]} placeholder={provider === "tavily" ? "tvly-…" : "BSA…"} />
          </div>
        </Row>
      </Collapse>
      <Collapse open={needsUrl || (provider === "auto" && !!baseUrl)}>
        <Row title={t("websearch.baseUrl")} hint={t("websearch.baseUrl.desc")}>
          <input type="url" className="voice-input" value={baseUrl} placeholder="http://searxng.local:8080" onChange={(e) => setBaseUrl(e.target.value)} />
        </Row>
      </Collapse>
      <div className="websearch-actions">
        <AnimatePresence mode="wait" initial={false}>
          {test && test !== "running" && (
            <motion.span key={test.text} className={`websearch-test ${test.ok ? "ok" : "fail"}`} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
              {test.ok ? <CheckIcon size={13} /> : <AlertIcon size={13} />}
              {test.text}
            </motion.span>
          )}
        </AnimatePresence>
        <button type="button" className="btn small" disabled={!data || provider === "disabled" || test === "running"} onClick={() => void runTest()}>
          {test === "running" && <Spinner size={12} />}
          {t("websearch.test")}
        </button>
        <button type="button" className="btn small primary" disabled={!dirty || saving} onClick={() => void save()}>
          {saving && <Spinner size={12} />}
          {t("common.save")}
        </button>
      </div>
    </section>
  );
}
