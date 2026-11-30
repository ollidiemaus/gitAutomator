// The options page: add and remove Watches, then Save. All checks that
// matter (is this folder a git checkout?) happen in the app, which also
// cleans up what is saved.

interface WatchConfig {
  programs: string[];
  repository: string;
  commitMessage: string;
}

interface OptionsView {
  watches: WatchConfig[];
  defaultCommitMessage: string;
}

interface TauriGlobal {
  core: { invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> };
  dialog: { open(options: { directory: boolean; multiple: boolean; title?: string }): Promise<string | null> };
}

const tauri = (window as unknown as { __TAURI__: TauriGlobal }).__TAURI__;

let watches: WatchConfig[] = [];
let defaultCommitMessage = "Sync from {host} {date} {time}";

const list = document.getElementById("watches") as HTMLElement;
const template = document.getElementById("watch-template") as HTMLTemplateElement;
const message = document.getElementById("message") as HTMLElement;
const saveButton = document.getElementById("save") as HTMLButtonElement;

function say(text: string, error = false): void {
  message.textContent = text;
  message.classList.toggle("error", error);
}

function changed(): void {
  say("Unsaved changes");
}

function errorText(err: unknown): string {
  return typeof err === "string" ? err : err instanceof Error ? err.message : String(err);
}

function addProgram(watch: WatchConfig, name: string): boolean {
  const trimmed = name.trim();
  if (!trimmed || watch.programs.some((p) => p.toLowerCase() === trimmed.toLowerCase())) {
    return false;
  }
  watch.programs.push(trimmed);
  changed();
  return true;
}

function render(): void {
  list.replaceChildren();
  if (watches.length === 0) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = "No Watches yet. Add one to start Syncing.";
    list.append(empty);
  }
  watches.forEach((watch, index) => list.append(renderWatch(watch, index)));
}

function renderWatch(watch: WatchConfig, index: number): HTMLElement {
  const node = (template.content.cloneNode(true) as DocumentFragment).firstElementChild as HTMLElement;
  const q = <T extends Element>(selector: string) => node.querySelector(selector) as T;

  q<HTMLElement>("h2").textContent = watches.length > 1 ? `Watch ${index + 1}` : "Watch";

  q<HTMLButtonElement>(".remove-watch").addEventListener("click", () => {
    watches.splice(index, 1);
    changed();
    render();
  });

  const repository = q<HTMLInputElement>(".repository");
  const repositoryError = q<HTMLElement>(".repository-error");
  repository.value = watch.repository;
  q<HTMLButtonElement>(".choose-folder").addEventListener("click", async () => {
    const picked = await tauri.dialog.open({ directory: true, multiple: false, title: "Choose the Repository" });
    if (!picked) return;
    try {
      watch.repository = await tauri.core.invoke<string>("check_repository", { path: picked });
      repository.value = watch.repository;
      repositoryError.hidden = true;
      changed();
    } catch (err) {
      repositoryError.textContent = errorText(err);
      repositoryError.hidden = false;
    }
  });

  const programs = q<HTMLUListElement>(".programs");
  const drawPrograms = () => {
    programs.replaceChildren();
    if (watch.programs.length === 0) {
      const none = document.createElement("li");
      none.className = "none";
      none.textContent = "None yet";
      programs.append(none);
    }
    watch.programs.forEach((name, i) => {
      const item = document.createElement("li");
      item.textContent = name;
      const remove = document.createElement("button");
      remove.type = "button";
      remove.title = `Remove ${name}`;
      remove.textContent = "×";
      remove.addEventListener("click", () => {
        watch.programs.splice(i, 1);
        changed();
        drawPrograms();
      });
      item.append(remove);
      programs.append(item);
    });
  };
  drawPrograms();

  const programName = q<HTMLInputElement>(".program-name");
  const addTyped = () => {
    if (addProgram(watch, programName.value)) drawPrograms();
    programName.value = "";
  };
  q<HTMLButtonElement>(".add-program").addEventListener("click", addTyped);
  programName.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      addTyped();
    }
  });

  const running = q<HTMLSelectElement>(".running");
  let loaded = false;
  const loadRunning = async () => {
    if (loaded) return;
    loaded = true;
    try {
      const names = await tauri.core.invoke<string[]>("running_programs");
      for (const name of names) {
        const option = document.createElement("option");
        option.value = name;
        option.textContent = name;
        running.append(option);
      }
    } catch (err) {
      say(errorText(err), true);
    }
  };
  running.addEventListener("focus", loadRunning);
  running.addEventListener("mousedown", loadRunning);
  running.addEventListener("change", () => {
    if (addProgram(watch, running.value)) drawPrograms();
    running.value = "";
  });

  const commitMessage = q<HTMLInputElement>(".commit-message");
  commitMessage.value = watch.commitMessage;
  commitMessage.placeholder = defaultCommitMessage;
  commitMessage.addEventListener("input", () => {
    watch.commitMessage = commitMessage.value;
    changed();
  });

  return node;
}

(document.getElementById("add-watch") as HTMLButtonElement).addEventListener("click", () => {
  watches.push({ programs: [], repository: "", commitMessage: defaultCommitMessage });
  changed();
  render();
});

saveButton.addEventListener("click", async () => {
  saveButton.disabled = true;
  try {
    watches = await tauri.core.invoke<WatchConfig[]>("save_watches", { watches });
    render();
    say("Saved");
  } catch (err) {
    say(errorText(err), true);
  } finally {
    saveButton.disabled = false;
  }
});

async function load(): Promise<void> {
  try {
    const view = await tauri.core.invoke<OptionsView>("get_options");
    watches = view.watches;
    defaultCommitMessage = view.defaultCommitMessage;
  } catch (err) {
    say(errorText(err), true);
  }
  render();
}

load();
