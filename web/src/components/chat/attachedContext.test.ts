import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { contextProviderOf, parseAttachedContexts } from "./attachedContext.ts";

describe("attached context blocks", () => {
  it("parses and strips <attached_context> blocks", () => {
    const text = `<attached_context provider="gh" ref="pr/248" title="Fix &quot;x&quot; &lt;y&gt;" uri="https://x" fetched_at="2026-12-18T00:00:00Z" truncated="true">
diff --git
</attached_context>

<attached_context provider="kit:jira" ref="PROJ-42" title="" fetched_at="t">
body
</attached_context>

please review`;
    const { contexts, rest } = parseAttachedContexts(text);
    assert.equal(rest.trim(), "please review");
    assert.deepEqual(contexts[0], {
      provider: "gh",
      ref: "pr/248",
      title: 'Fix "x" <y>',
      uri: "https://x",
      fetchedAt: "2026-12-18T00:00:00Z",
      truncated: true,
      mention: "gh:pr/248",
    });
    assert.equal(contexts[1].title, "PROJ-42");
    assert.equal(contexts[1].mention, "kit:jira:PROJ-42");
  });

  it("finds the provider of a mention by its longest prefix", () => {
    const p = (prefix: string) => ({ prefix, label: prefix, description: "", plugin_id: "x", provider_id: "y" });
    const providers = [p("gh"), p("kit:gh")];
    assert.equal(contextProviderOf("kit:gh:pr/1", providers)?.prefix, "kit:gh");
    assert.equal(contextProviderOf("@gh:pr/1", providers)?.prefix, "gh");
    assert.equal(contextProviderOf("src/gh.rs", providers), undefined);
  });
});
