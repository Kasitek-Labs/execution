const $ = (id) => document.getElementById(id);

const state = {
  token: localStorage.getItem("kasitek.engine.token") ?? "",
  tenant: localStorage.getItem("kasitek.engine.tenant") ?? "default",
  controls: localStorage.getItem("kasitek.engine.controls") === "1",
  executions: [],
  selected: null,
  detail: null,
  events: [],
  children: [],
};

function el(tag, attributes = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attributes)) {
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = value;
    else if (key === "onclick") node.addEventListener("click", value);
    else node.setAttribute(key, value);
  }
  for (const child of children) {
    if (child === undefined || child === null) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

function json(value) {
  return JSON.stringify(value, null, 2);
}

function time(ms) {
  if (!ms) return "—";
  return new Date(Number(ms)).toLocaleString();
}

function relative(ms) {
  if (!ms) return "—";
  const seconds = Math.max(0, Math.round((Date.now() - Number(ms)) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  if (seconds < 3600) return `${Math.round(seconds / 60)}m ago`;
  if (seconds < 86400) return `${Math.round(seconds / 3600)}h ago`;
  return `${Math.round(seconds / 86400)}d ago`;
}

function duration(detail) {
  if (!detail?.created_at || !detail?.updated_at) return "—";
  const ms = Math.max(0, Number(detail.updated_at) - Number(detail.created_at));
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.round(ms / 60_000)}m`;
}

function statusClass(status) {
  return `status ${String(status).replaceAll("_", "-")}`;
}

function headers() {
  const value = { "x-tenant-id": state.tenant || "default" };
  if (state.token) value.authorization = `Bearer ${state.token}`;
  return value;
}

async function api(path, options = {}) {
  const response = await fetch(path, {
    ...options,
    headers: {
      ...headers(),
      ...(options.body ? { "content-type": "application/json" } : {}),
      ...(options.headers ?? {}),
    },
  });
  if (!response.ok) {
    throw new Error(`${response.status}: ${await response.text()}`);
  }
  return response.status === 204 ? undefined : response.json();
}

function setConnection(text, className) {
  const pill = $("connection");
  pill.textContent = text;
  pill.className = `pill ${className}`;
}

async function loadRuns() {
  try {
    const executions = await api("/v1/executions");
    state.executions = [...executions].sort((a, b) => Number(b.created_at) - Number(a.created_at));
    setConnection(`${state.executions.length} runs`, "ok");
    renderRuns();
    if (state.selected) {
      const stillThere = state.executions.some((item) => item.id === state.selected);
      if (stillThere) await selectRun(state.selected, false);
    }
  } catch (error) {
    setConnection("connection failed", "bad");
    console.error(error);
  }
}

function renderRuns() {
  const search = $("search").value.trim().toLowerCase();
  const status = $("status").value;
  const runs = state.executions.filter((execution) => {
    const text = `${execution.id} ${execution.workload?.name ?? ""} ${execution.status}`.toLowerCase();
    return (!search || text.includes(search)) && (!status || execution.status === status);
  });
  $("run-count").textContent = String(runs.length);
  const list = $("runs");
  list.replaceChildren();
  if (!runs.length) {
    list.append(el("li", { class: "empty", text: "No runs match this filter." }));
    return;
  }
  for (const execution of runs) {
    list.append(
      el(
        "li",
        {
          class: `run${execution.id === state.selected ? " active" : ""}`,
          onclick: () => selectRun(execution.id),
        },
        el("div", { class: "run-id", text: execution.id }),
        el(
          "div",
          { class: "run-workload" },
          el("span", { text: execution.workload?.name ?? "—" }),
          el("span", { class: statusClass(execution.status), text: execution.status }),
        ),
        el(
          "div",
          { class: "run-meta" },
          el("span", { text: `v${execution.workload?.version ?? "?"}` }),
          el("span", { text: relative(execution.created_at) }),
        ),
      ),
    );
  }
}

async function selectRun(id, scroll = true) {
  state.selected = id;
  renderRuns();
  try {
    const [detail, events, children] = await Promise.all([
      api(`/v1/executions/${encodeURIComponent(id)}`),
      loadEvents(id),
      api(`/v1/executions/${encodeURIComponent(id)}/children`),
    ]);
    state.detail = detail;
    state.events = events;
    state.children = children;
    renderDetail();
    if (scroll) $("detail").scrollIntoView({ behavior: "smooth", block: "start" });
  } catch (error) {
    $("detail").replaceChildren(
      el("div", { class: "empty" }, el("h2", { text: "Could not load run" }), el("p", { class: "muted", text: String(error) })),
    );
  }
}

async function loadEvents(id) {
  const response = await fetch(`/v1/executions/${encodeURIComponent(id)}/events`, {
    headers: { ...headers(), accept: "text/event-stream" },
  });
  if (!response.ok) throw new Error(`${response.status}: ${await response.text()}`);
  const text = await response.text();
  const events = [];
  for (const line of text.split("\n")) {
    if (!line.startsWith("data:")) continue;
    const data = line.slice(5).trim();
    if (data) {
      try {
        events.push(JSON.parse(data));
      } catch {
        // Ignore malformed event lines.
      }
    }
  }
  return events;
}

function usageSummary(detail) {
  let inputTokens = 0;
  let outputTokens = 0;
  let totalTokens = 0;
  let costUsd = 0;
  for (const step of Object.values(detail.steps ?? {})) {
    const usage = step.output?.usage;
    if (!usage) continue;
    inputTokens += Number(usage.inputTokens ?? 0);
    outputTokens += Number(usage.outputTokens ?? 0);
    totalTokens += Number(usage.totalTokens ?? 0);
    costUsd += Number(usage.costUsd ?? 0);
  }
  return { inputTokens, outputTokens, totalTokens, costUsd };
}

function metric(label, value, small = false) {
  return el(
    "div",
    { class: "metric" },
    el("span", { class: "label", text: label }),
    el("span", { class: `value${small ? " small" : ""}`, text: String(value) }),
  );
}

function section(title, body) {
  return el("section", { class: "section" }, el("h3", { text: title }), body);
}

function detailsSummary(title, body) {
  return el(
    "details",
    { class: "section" },
    el("summary", {}, el("h3", { text: title })),
    body,
  );
}

function renderDetail() {
  const detail = state.detail;
  if (!detail) return;
  const steps = Object.values(detail.steps ?? {}).sort(
    (a, b) => (Number(a.committed_at) || 0) - (Number(b.committed_at) || 0),
  );
  const usage = usageSummary(detail);
  const container = $("detail");
  container.replaceChildren();

  container.append(
    el(
      "div",
      { class: "detail-head" },
      el(
        "div",
        { class: "detail-title" },
        el("p", { class: "eyebrow", text: `${detail.workload?.name ?? "—"} @ ${detail.workload?.version ?? "?"}` }),
        el("h2", { text: detail.id }),
        el("span", { class: statusClass(detail.status), text: detail.status }),
      ),
      el(
        "div",
        { class: "detail-actions" },
        el("button", { class: "button ghost", text: "Refresh", onclick: () => selectRun(detail.id, false) }),
        actionButton(detail, "pause", "Pause", () => ({})),
        actionButton(detail, "resume", "Resume", () => ({})),
        actionButton(detail, "cancel", "Cancel", () => {
          const reason = prompt("Cancellation reason", "operator request");
          return reason ? { reason } : null;
        }, "danger"),
      ),
    ),
    el(
      "div",
      { class: "metrics" },
      metric("Steps", steps.length),
      metric("Attempts", (detail.attempts ?? []).length),
      metric("Tokens", usage.totalTokens),
      metric("Cost", `$${usage.costUsd.toFixed(4)}`),
      metric("Duration", duration(detail)),
      metric("Depth", detail.depth ?? 0),
    ),
    section("Steps", stepsList(steps)),
    section("Attempts", attemptsTable(detail.attempts ?? [])),
    section("Events", timeline(state.events)),
    detailsSummary("Result", pre(detail.result ?? "No result yet.")),
    detailsSummary("Wait", pre(detail.wait ?? "No active wait.")),
    detailsSummary("State", pre(detail.state && Object.keys(detail.state).length ? detail.state : "No keyed state.")),
    detailsSummary("Children", childrenList(state.children)),
    detailsSummary("Deploy impact", impactCard(detail)),
  );
}

function pre(value) {
  return el("pre", { text: typeof value === "string" ? value : json(value) });
}

function stepsList(steps) {
  if (!steps.length) return el("p", { class: "muted", text: "No committed steps." });
  const list = el("div", { class: "steps" });
  steps.forEach((step, index) => {
    list.append(
      el(
        "div",
        { class: "step" },
        el("span", { class: "step-index", text: String(index + 1).padStart(2, "0") }),
        el(
          "div",
          {},
          el("span", { class: "step-key", text: step.key }),
          el("span", { class: "step-kind", text: step.kind }),
        ),
        el("span", { class: "step-time", text: time(step.committed_at) }),
        el(
          "div",
          { class: "step-output" },
          el(
            "details",
            {},
            el("summary", { text: "Peek output" }),
            pre(step.output),
          ),
        ),
      ),
    );
  });
  return list;
}

function attemptsTable(attempts) {
  if (!attempts.length) return el("p", { class: "muted", text: "No attempts yet." });
  const table = el(
    "table",
    {},
    el(
      "thead",
      {},
      el(
        "tr",
        {},
        el("th", { text: "Attempt" }),
        el("th", { text: "Worker" }),
        el("th", { text: "Fencing" }),
        el("th", { text: "Outcome" }),
        el("th", { text: "Ended" }),
      ),
    ),
  );
  const body = el("tbody");
  for (const attempt of attempts) {
    body.append(
      el(
        "tr",
        {},
        el("td", { class: "mono", text: attempt.attempt_id }),
        el("td", { text: attempt.worker_id }),
        el("td", { text: String(attempt.fencing_token) }),
        el("td", { text: attempt.outcome }),
        el("td", { text: time(attempt.ended_at) }),
      ),
    );
  }
  table.append(body);
  return table;
}

function timeline(events) {
  if (!events.length) return el("p", { class: "muted", text: "No events yet." });
  const list = el("div", { class: "timeline" });
  for (const event of events) {
    list.append(
      el(
        "div",
        { class: "event" },
        el("span", { class: "type", text: event.type ?? "event" }),
        el("span", { class: "muted", text: event.data ? JSON.stringify(event.data) : "" }),
        el("span", { class: "at", text: time(event.at) }),
      ),
    );
  }
  return list;
}

function childrenList(children) {
  if (!children.length) return el("p", { class: "muted", text: "No child executions." });
  const list = el("div", { class: "timeline" });
  for (const child of children) {
    list.append(
      el(
        "div",
        { class: "event", onclick: () => selectRun(child.id) },
        el("span", { class: "type", text: child.id }),
        el("span", { class: "muted", text: `${child.workload?.name ?? "—"} v${child.workload?.version ?? "?"}` }),
        el("span", { class: "at", text: child.status }),
      ),
    );
  }
  return list;
}

function impactCard(detail) {
  const target = el("input", { placeholder: "target version" });
  const result = el("p", { class: "muted", text: "Run a structural shadow replay against another workload version." });
  const check = el("button", {
    class: "button ghost",
    text: "Check impact",
    onclick: async () => {
      const version = target.value.trim();
      if (!version) return;
      try {
        const impact = await api(
          `/v1/workloads/${encodeURIComponent(detail.workload?.name ?? "")}/impact?from=${encodeURIComponent(detail.workload?.version ?? "")}&to=${encodeURIComponent(version)}`,
        );
        result.replaceChildren();
        if (!impact.target_contract_found) {
          result.append(el("span", { text: "No contract registered for the target version." }));
          return;
        }
        result.append(el("span", { text: `${impact.breaking.length} breaking, ${impact.safe.length} safe` }));
      } catch (error) {
        result.textContent = String(error);
      }
    },
  });
  return el("div", {}, el("div", { class: "detail-actions" }, target, check), result);
}

function actionButton(detail, action, label, bodyFactory, extraClass = "") {
  const disabled = !state.controls;
  return el("button", {
    class: `button ghost${extraClass ? ` ${extraClass}` : ""}`,
    text: label,
    disabled,
    onclick: async () => {
      if (!state.controls) return;
      const payload = bodyFactory();
      if (!payload) return;
      try {
        await api(`/v1/executions/${encodeURIComponent(detail.id)}/${action}`, {
          method: "POST",
          body: JSON.stringify(payload),
        });
        await selectRun(detail.id, false);
        await loadRuns();
      } catch (error) {
        alert(String(error));
      }
    },
  });
}

$("token").value = state.token;
$("tenant").value = state.tenant;
$("controls").checked = state.controls;

$("connect").addEventListener("click", async () => {
  state.token = $("token").value.trim();
  state.tenant = $("tenant").value.trim() || "default";
  localStorage.setItem("kasitek.engine.token", state.token);
  localStorage.setItem("kasitek.engine.tenant", state.tenant);
  await loadRuns();
});

$("refresh").addEventListener("click", loadRuns);
$("search").addEventListener("input", renderRuns);
$("status").addEventListener("change", renderRuns);
$("controls").addEventListener("change", () => {
  state.controls = $("controls").checked;
  localStorage.setItem("kasitek.engine.controls", state.controls ? "1" : "0");
  if (state.detail) renderDetail();
});

loadRuns();
setInterval(() => {
  if (state.token || state.tenant) loadRuns();
}, 5000);
