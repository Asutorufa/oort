import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  formatSessionMentionPath,
  isSessionOnlyMentionQuery,
  nextSessionMentionMode,
  parseReferencedSessions,
  parseSessionMentionPath,
} from "./sessionMention.ts";

describe("session mention helpers", () => {
  it("parses and formats session mention paths", () => {
    assert.deepEqual(parseSessionMentionPath("session:abc123"), {
      sessionId: "abc123",
      mode: "summary",
    });
    assert.deepEqual(parseSessionMentionPath("session:abc123:last_turn"), {
      sessionId: "abc123",
      mode: "last_turn",
    });
    assert.deepEqual(parseSessionMentionPath("session:abc123:recent_turns"), {
      sessionId: "abc123",
      mode: "recent_turns",
    });
    assert.equal(parseSessionMentionPath("src/main.rs"), null);
    assert.equal(formatSessionMentionPath("abc123", "summary"), "session:abc123");
    assert.equal(formatSessionMentionPath("abc123", "last_turn"), "session:abc123:last_turn");
    assert.equal(nextSessionMentionMode("summary"), "last_turn");
    assert.equal(nextSessionMentionMode("last_turn"), "recent_turns");
    assert.equal(nextSessionMentionMode("recent_turns"), "summary");
  });

  it("extracts <referenced_session> blocks from user messages", () => {
    const raw = `<referenced_session id="s1" title="Auth &amp; &quot;JWT&quot;" mode="summary" updated_at="2026-12-03">
Use RS256 with rotating JWKS.
</referenced_session>

Implement the middleware now.`;
    const parsed = parseReferencedSessions(raw);
    assert.equal(parsed.sessions.length, 1);
    assert.deepEqual(parsed.sessions[0], {
      id: "s1",
      title: 'Auth & "JWT"',
      mode: "summary",
      updatedAt: "2026-12-03",
      body: "Use RS256 with rotating JWKS.",
    });
    assert.equal(parsed.rest.trim(), "Implement the middleware now.");
  });

  it("detects @s and @session shortcuts without matching file prefixes", () => {
    assert.equal(isSessionOnlyMentionQuery("s"), true);
    assert.equal(isSessionOnlyMentionQuery("s:auth"), true);
    assert.equal(isSessionOnlyMentionQuery("session"), true);
    assert.equal(isSessionOnlyMentionQuery("session:Auth"), true);
    assert.equal(isSessionOnlyMentionQuery("src/main.rs"), false);
    assert.equal(isSessionOnlyMentionQuery("style.css"), false);
    assert.equal(isSessionOnlyMentionQuery(""), false);
  });
});
