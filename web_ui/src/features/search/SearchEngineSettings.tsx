import { useEffect, useState } from "react";
import { Search } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import {
  fetch_search_engine,
  save_search_engine,
  test_search_engine,
  type SearchEngineId,
  type SearchHit,
} from "../../lib.js";

const ENGINES: { id: SearchEngineId; label: string; hint: string }[] = [
  { id: "duckduckgo", label: "DuckDuckGo", hint: "real web results, no key — the default" },
  { id: "brave", label: "Brave Search", hint: "Brave Search API key (free tier at api.search.brave.com)" },
  { id: "searxng", label: "SearXNG", hint: "your own SearXNG instance with the JSON format enabled" },
];

const DEFAULT_TEST_QUERY = "rust async runtime";

export default function SearchEngineSettings() {
  const [engine, setEngine] = useState<SearchEngineId>("duckduckgo");
  const [url, setUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [keySet, setKeySet] = useState(false);
  const [query, setQuery] = useState(DEFAULT_TEST_QUERY);
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [probe, setProbe] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [denied, setDenied] = useState("");

  useEffect(() => {
    fetch_search_engine()
      .then((s) => {
        setEngine(s.engine);
        setUrl(s.url);
        setKeySet(s.api_key_set);
      })
      .catch((err: unknown) => setDenied(err instanceof Error ? err.message : String(err)));
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const s = await save_search_engine(engine, {
        api_key: engine === "brave" && apiKey ? apiKey : undefined,
        url: engine === "searxng" ? url : undefined,
      });
      setKeySet(s.api_key_set);
      setApiKey("");
      toast(`web search: ${ENGINES.find((x) => x.id === s.engine)?.label}`, "success");
      await run_test();
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy(false);
    }
  }

  async function run_test() {
    setProbe(null);
    setHits(null);
    try {
      const found = await test_search_engine(query.trim() || DEFAULT_TEST_QUERY);
      setHits(found);
      setProbe({ ok: true, text: `${found.length} result${found.length === 1 ? "" : "s"}` });
    } catch (err: unknown) {
      setProbe({ ok: false, text: err instanceof Error ? err.message : String(err) });
    }
  }

  if (denied) {
    return (
      <section className="provider-section" aria-label="web search">
        <h3>
          <Search size={14} /> web search
        </h3>
        <p className="sub">Only the owner can change the search engine ({denied}).</p>
      </section>
    );
  }

  return (
    <section className="provider-section" aria-label="web search">
      <h3>
        <Search size={14} /> web search
      </h3>
      <p className="sub">
        The engine behind <code>TOOL: SEARCH</code> and the chat&apos;s search modes. Every engine runs inside the
        backend in Rust — no extra program to install.
      </p>
      <form className="settings-form" onSubmit={save} aria-label="search engine">
        <div className="mcp-kind" role="radiogroup" aria-label="engine">
          {ENGINES.map((x) => (
            <label key={x.id} title={x.hint}>
              <input type="radio" name="search-engine" checked={engine === x.id} onChange={() => setEngine(x.id)} />
              {x.label}
            </label>
          ))}
        </div>
        <p className="hint">{ENGINES.find((x) => x.id === engine)?.hint}</p>
        {engine === "brave" && (
          <>
            <label htmlFor="search-api-key">API key {keySet ? "(stored)" : ""}</label>
            <input
              id="search-api-key"
              type="password"
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              placeholder={keySet ? "•••••••• — leave blank to keep" : "BSA…"}
              autoComplete="off"
            />
          </>
        )}
        {engine === "searxng" && (
          <>
            <label htmlFor="search-url">SearXNG URL</label>
            <input
              id="search-url"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="http://127.0.0.1:8888"
              spellCheck={false}
            />
          </>
        )}
        <label htmlFor="search-test-query">test query</label>
        <input id="search-test-query" value={query} onChange={(e) => setQuery(e.target.value)} spellCheck={false} />
        <div className="local-actions">
          <button type="submit" disabled={busy}>
            {busy ? "searching…" : "save & test search"}
          </button>
          <button type="button" disabled={busy} onClick={() => void run_test()}>
            test only
          </button>
        </div>
      </form>
      {probe && (
        <p className={probe.ok ? "local-probe ok" : "local-probe fail"} role="status">
          {probe.text}
        </p>
      )}
      {hits && hits.length > 0 && (
        <ol className="search-hits" aria-label="search results">
          {hits.map((h) => (
            <li key={h.url}>
              <a href={h.url} target="_blank" rel="noreferrer">
                {h.title}
              </a>
              <code>{h.url}</code>
              {h.snippet && <p>{h.snippet}</p>}
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
