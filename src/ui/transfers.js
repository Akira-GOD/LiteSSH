// A job captures one tab and one remote path at enqueue time. Never consult the
// selected tab to decide where to send a delayed upload or download.
export class TransferQueue {
  jobs = [];
  running = false;
  constructor({ available, execute, changed }) {
    this.available = available;
    this.execute = execute;
    this.changed = changed;
  }
  enqueue(items) {
    if (!items.length) return false;
    const retained = this.jobs.filter((j) => j.tab);
    if (retained.length + items.length > 100) return false;
    this.jobs = [
      ...this.jobs.filter((j) => !j.tab).slice(-50),
      ...retained,
      ...items.map((item) => ({ ...item, owner: item.tab.name, state: "waiting", error: "" })),
    ];
    this.changed();
    this.pump();
    return true;
  }
  finish(job, state) {
    job.state = state;
    job.file = null;
    job.tab = null;
  }
  cancel(job) {
    if (job.state !== "waiting") return;
    this.finish(job, "cancelled");
    this.changed();
  }
  retry(job) {
    if (job.state !== "error" || !this.available(job.tab)) return;
    job.error = "";
    job.state = "waiting";
    this.changed();
    this.pump();
  }
  detach(tab) {
    for (const job of this.jobs) {
      if (job.tab !== tab) continue;
      if (job.state === "waiting") this.finish(job, "cancelled");
      if (job.state === "error") this.finish(job, "error");
    }
    this.changed();
  }
  clear() {
    this.jobs = this.jobs.filter((j) => ["waiting", "running"].includes(j.state));
    this.changed();
  }
  async pump() {
    if (this.running) return;
    this.running = true;
    try {
      for (;;) {
        const job = this.jobs.find((j) => j.state === "waiting");
        if (!job) break;
        if (!this.available(job.tab)) {
          this.cancel(job);
          continue;
        }
        job.state = "running";
        this.changed();
        try {
          await this.execute(job);
          this.finish(job, "done");
        } catch (e) {
          job.error = e.message || "传输失败";
          job.state = "error";
          if (!this.available(job.tab)) this.finish(job, "error");
        }
        this.changed();
      }
    } finally {
      this.running = false;
    }
  }
}

export function createTransfers(options) {
  const list = document.querySelector("#transfer-list");
  const count = document.querySelector("#transfer-count");
  const summary = document.querySelector("#transfer-summary");
  const clear = document.querySelector("#transfer-clear");
  const labels = { waiting: "等待中", running: "传输中", error: "失败", cancelled: "已取消", done: "已完成" };
  const queue = new TransferQueue({ ...options, changed: render });
  function render() {
    const pending = queue.jobs.filter((j) => ["waiting", "running"].includes(j.state)).length;
    const failed = queue.jobs.filter((j) => j.state === "error").length;
    count.textContent = pending ? String(pending) : failed ? "!" : "";
    count.classList.toggle("error", !!failed);
    summary.textContent = queue.jobs.length
      ? "共 " + queue.jobs.length + " 项  ·  待完成 " + pending + "  ·  失败 " + failed
      : "暂无传输任务";
    clear.disabled = queue.jobs.length === pending;
    list.replaceChildren();
    for (const job of queue.jobs) {
      const row = document.createElement("div");
      row.className = "transfer-row " + job.state;
      const state = job.state === "done" && !job.fileUpload ? "已交给下载管理器" : labels[job.state];
      for (const value of [job.fileUpload ? "↑ 上传" : "↓ 下载", job.owner, job.path, job.error || state]) {
        const span = document.createElement("span");
        span.textContent = value;
        span.title = value;
        row.append(span);
      }
      if (job.state === "waiting" || (job.state === "error" && options.available(job.tab))) {
        const action = document.createElement("button");
        action.textContent = job.state === "waiting" ? "取消" : "重试";
        action.onclick = () => (job.state === "waiting" ? queue.cancel(job) : queue.retry(job));
        row.append(action);
      }
      list.append(row);
    }
  }
  clear.onclick = () => queue.clear();
  render();
  return queue;
}
