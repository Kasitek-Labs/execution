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

async function loadRuns() {
  try {
    state.executions = await api("/v1/executions");
    $("connection").textContent = `${state.executions.length} executions`;
    $("connection").className = "pill ok";
    renderRuns();
    if (state.selected) {
      const stillThere = state.executions.some((item) => item.id === state.selected);
      if (stillThere) {
        await selectRun(state.selected, false);
      }
    }
  } catch (error) {
    $("connection").textContent = "connection failed";
    $("connection").className = "pill bad";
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
        el("div", { class: "id", text: execution.id }),
        el(
          "div",
          { class: "meta" },
          el("span", { text: execution.workload?.name ?? "—" }),
          el("span", { class: statusClass(execution.status), text: execution.status }),
        ),
        el(
          "div",
          { class: "meta" },
          el("span", { text: `v${execution.workload?.version ?? "?"}` }),
          el("span", { text: time(execution.updated_at) }),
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
    $("detail").replaceChildren(el("p", { class: "empty", text: String(error) }));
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
    if (data) events.push(JSON.parse(data));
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

function renderDetail() {
  const detail = state.detail;
  if (!detail) return;
  const steps = Object.values(detail.steps ?? {});
  const usage = usageSummary(detail);
  const liveSameVersion = state.executions.filter(
    (execution) =>
      execution.status === "running" &&
      execution.workload?.name === detail.workload?.name &&
      execution.workload?.version === detail.workload?.version,
  ).length;

  const container = $("detail");
  container.replaceChildren();

  container.append(
    el(
      "div",
      { class: "detail-head" },
      el("p", { class: "eyebrow", text: `${detail.workload?.name ?? "—"} @ ${detail.workload?.version ?? "?"}` }),
      el("h2", { text: detail.id }),
      el("span", { class: statusClass(detail.status), text: detail.status }),
    ),
    el(
      "div",
      { class: "grid" },
      card("Steps", steps.length),
      card("Attempts", (detail.attempts ?? []).length),
      card("Tokens", usage.totalTokens),
      card("Cost", `$${usage.costUsd.toFixed(4)}`),
      card(
        "Budget",
        detail.budget?.max_tokens
          ? `${detail.usage?.tokens ?? 0} / ${detail.budget.max_tokens}`
          : "unlimited",
      ),
      card("Depth", detail.depth ?? 0),
    ),
    el(
      "div",
      { class: "actions" },
      el("button", { class: "secondary", text: "Refresh", onclick: () => selectRun(detail.id) }),
      actionButton(detail, "pause", "Pause", () => ({})),
      actionButton(detail, "resume", "Resume", () => ({})),
      actionButton(detail, "cancel", "Cancel", () => {
        const reason = prompt("Cancellation reason", "operator request");
        return reason ? { reason } : null;
      }, "danger"),
    ),
    impactCard(detail, liveSameVersion),
    section("Wait", detail.wait ? el("pre", { text: json(detail.wait) }) : el("p", { class: "muted", text: "No active wait." })),
    section("Result", detail.result ? el("pre", { text: json(detail.result) }) : el("p", { class: "muted", text: "No result yet." })),
    section(
      "State",
      detail.state && Object.keys(detail.state).length
        ? el("pre", { text: json(detail.state) })
        : el("p", { class: "muted", text: "No keyed state." }),
    ),
    section("Children", childrenList(state.children)),
    section("Steps", stepsTable(steps)),
    section("Attempts", attemptsTable(detail.attempts ?? [])),
    section("Events", timeline(state.events)),
  );
}

function childrenList(children) {
  if (!children.length) return el("p", { class: "muted", text: "No child executions." });
  const list = el("div", { class: "timeline" });
  for (const child of children) {
    list.append(
      el(
        "div",
        { class: "event", onclick: () => selectRun(child.id) },
        el("div", { class: "type", text: child.id }),
        el("div", { class: "at", text: `${child.status} · depth ${child.depth ?? "?"}` }),
      ),
    );
  }
  return list;
}

function card(label, value) {
  return el(
    "div",
    { class: "card" },
    el("div", { class: "label", text: label }),
    el("div", { class: "value", text: String(value) }),
  );
}

function impactCard(detail, liveSameVersion) {
  const target = el("input", { placeholder: "target version" });
  const result = el("p", {
    class: "muted",
    text: "Enter a target version to run a structural shadow replay.",
  });
  const check = el("button", {
    class: "secondary",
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
        result.append(
          el("span", {
            text: `${impact.breaking.length} breaking, ${impact.safe.length} safe`,
          }),
        );
        if (impact.breaking.length) {
          const list = el("ul");
          for (const item of impact.breaking) {
            list.append(
              el("li", {
                text: `${item.execution_id} — missing: ${(item.missing_steps ?? []).join(", ") || "none"}; changed: ${(item.changed_steps ?? []).join(", ") || "none"}`,
              }),
            );
          }
          result.append(list);
        }
      } catch (error) {
        result.textContent = String(error);
      }
    },
  });
  const pin = detail.paused
    ? el("button", {
        class: "secondary",
        text: "Pin version",
        onclick: async () => {
          const version = prompt("New workload version", detail.workload?.version ?? "");
          if (!version) return;
          try {
            await api(`/v1/executions/${encodeURIComponent(detail.id)}/reassign`, {
              method: "POST",
              body: JSON.stringify({ version }),
            });
            await selectRun(detail.id);
          } catch (error) {
            alert(String(error));
          }
        },
      })
    : null;
  return el(
    "div",
    { class: "card" },
    el("div", { class: "label", text: "Deploy impact" }),
    el("div", {
      class: "value",
      text: `${liveSameVersion} live run(s) on this workload version`,
    }),
    el("div", { class: "actions" }, target, check, pin),
    result,
  );
}

function actionButton(detail, action, label, bodyFactory, extraClass = "") {
  const disabled = !state.controls;
  return el("button", {
    class: `${extraClass}${disabled ? " secondary" : ""}`.trim(),
    text: label,
    disabled,
    onclick: async () => {
      if (!state.controls) return;
      const body = bodyFactory();
      if (!body) return;
      try {
        await api(`/v1/executions/${encodeURIComponent(detail.id)}/${action}`, {
          method: "POST",
          body: JSON.stringify(body),
        });
        await selectRun(detail.id);
      } catch (error) {
        alert(String(error));
      }
    },
  });
}

function section(title, body) {
  return el("section", {}, el("h3", { text: title }), body);
}

function stepsTable(steps) {
  if (!steps.length) return el("p", { class: "muted", text: "No committed steps." });
  const table = el(
    "table",
    {},
    el("thead", {}, el("tr", {}, el("th", { text: "Key" }), el("th", { text: "Kind" }), el("th", { text: "Committed" }), el("th", { text: "Output" }))),
  );
  const body = el("tbody");
  for (const step of steps) {
    body.append(
      el(
        "tr",
        {},
        el("td", {}, el("code", { text: step.key })),
        el("td", { text: step.kind }),
        el("td", { text: time(step.committed_at) }),
        el("td", {}, el("details", {}, el("summary", { text: "view" }), el("pre", { text: json(step.output) }))),
      ),
    );
  }
  table.append(body);
  return table;
}

function attemptsTable(attempts) {
  if (!attempts.length) return el("p", { class: "muted", text: "No attempts yet." });
  const table = el(
    "table",
    {},
    el("thead", {}, el("tr", {}, el("th", { text: "Attempt" }), el("th", { text: "Worker" }), el("th", { text: "Fencing" }), el("th", { text: "Outcome" }), el("th", { text: "Ended" }))),
  );
  const body = el("tbody");
  for (const attempt of attempts) {
    body.append(
      el(
        "tr",
        {},
        el("td", {}, el("code", { text: attempt.attempt_id })),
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
    const type = event.type ?? "event";
    list.append(
      el(
        "div",
        { class: "event" },
        el("div", { class: "type", text: type }),
        el("div", { class: "at", text: time(event.at) }),
      ),
    );
  }
  return list;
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
