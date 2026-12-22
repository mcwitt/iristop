# iristop

A read-only terminal monitor for Iris clusters. Each row is an Iris job. The header shows GPU activity across reporting devices, including idle ones. Three heatmaps follow CPU usage, SM activity and HBM occupancy by cluster. Press **F** to inspect a job’s tasks and individual GPUs. Memory and Network follow the same cluster grouping and switch to the selected job’s hosts in focus. Capacity and Queue show which clusters have room and how long jobs are waiting. Rust, Ratatui and Crossterm provide incremental terminal drawing, keyboard input and a test backend for offline snapshots.

## Run

```sh
nix run . -- --demo --focus
nix run . -- --demo --cluster demo-amber
nix run . -- --demo --filter 'gpus>=4 band:batch'
nix run . -- --demo --snapshot --columns name,cluster,device,gpus,sm,cpu,mem,hbm,copy
```

With Cargo and Rust 1.88 or newer, use `cargo run --locked -- --demo`. For live data, put `cloudflared` on PATH and configure your trusted Iris hub in `~/.config/iristop/iristop.toml`. The Nix package supplies cloudflared. Replace these fictional values before running `iristop`.

```toml
hub_host = "iris.example.org"
hub_cluster = "demo-hub"
```

`hub_host` is a DNS hostname without a scheme, port or path. `hub_cluster` is the cluster name used for the hub’s own jobs and defaults to `hub`. Keep deployment details in a private configuration. Nix-generated files are readable by other local users. Only load configuration files you trust. Leave credentials out of the file. iristop reads the cached Cloudflare Access token in memory for the configured HTTPS origin and sends it only to that same origin. Redirects are disabled. If your session expires, refresh it with your normal Iris login procedure. Demo mode works without a hub or login.

Press **c** to choose a cluster for the whole dashboard. The picker shows job counts and free versus total GPUs on wider terminals. Type part of the name, use ↑ / ↓ to choose a match and press Enter to apply. Esc cancels. Choose **All clusters** at the top to reset. The header shows the active scope.

The picker starts at the configured `cluster` or `--cluster` value and defaults to all reporting clusters. Switching reuses the latest poll and each cluster’s history, including its queue and resource samples. It leaves the startup configuration untouched. The job filter stays active within the selected cluster. It narrows the job list and any per-job graphs. Cluster histories and summary totals stay independent of the filter.

Press **a** in the all-cluster overview to switch panels **1, 2, 3, 5, 6 and 7** between clusters and a single fleet total. The jobs table and queue keep their own groupings. Fleet CPU is weighted by requested cores, SM by reporting GPUs and HBM by reported memory capacity. Capacity sums advertised slots independently of telemetry coverage. Switching uses the existing history and keeps the preference when you return from focus or a single cluster.

**1 CPU**, **2 Memory**, **3 Network**, **5 SM** and **6 HBM** share the same cluster rows by default. Use **[** and **]** to page through clusters when space is tight. **CPU** shows usage as a percentage of requested cores across running tasks with both a fresh reading and a CPU request. This can exceed 100% and does not measure total host capacity. **SM** and **HBM** use the same readings as Capacity, including idle GPUs. Missing readings leave gaps.

`--snapshot` renders one 136 × 38 text frame (136 × 68 when focused) with the first page of results. `--demo` is completely offline and uses fictional jobs, simulated history and an independently simulated queue.

## Read the summaries

**7 Capacity** shows one row per GPU cluster or one fleet total. The meter and **Used** show the fraction of advertised GPUs held by admitted work. **Free GPUs** shows free/total. For example, `8/64` means 8 of the 64 advertised GPUs are available without preemption. Available cards can be spread across nodes or device types, so a particular job may still have to wait. **SM** and **HBM** measure activity and memory occupancy across reporting nodes, including idle ones. A full cluster can have low SM activity.

**8 Queue** groups jobs with pending tasks by priority band. **GPUs** counts only outstanding requests. For each job, iristop takes the age of its oldest pending task, measured from submission or the previous attempt’s finish on retry. **p50** is the median of those job ages. **Oldest** is the longest. A job with many tasks gets the same weight as a small job. These ages describe work waiting now and do not predict when a new job will start.

Press **u** to cycle between priority bands, users within each band, and individual jobs. The user and job path come from the Iris ID `/user/root[/child...]`. Each submission counts separately. The job view shows the longest waits first, with unknown waits last. Iris makes scheduling decisions as resources become available, so the list cannot predict dispatch order. Use **c** to restrict all three views to one cluster.

Press **w** for **Starts · 1h**. The grouping stays the same. This shows jobs first assigned in the last hour, their requested GPUs, and median and maximum time from job submission to first assignment. It includes jobs that have since finished. The footer tracks the current pending job count over time in both modes. **Handoff** separately counts jobs waiting at the hub for a peer with capacity or for that peer to acknowledge receipt. It appears only in the all-cluster view.

Both panels start visible. Press **7** or **8** to reclaim space for the heatmaps and job list. Narrow terminals stack the panels or reduce them to totals. Use **,** and **.** to page through longer lists.

## Memory and network

**2 Memory** shows percentages and, when space permits, byte counts. **Tasks** compares task RAM usage to RAM requests across running jobs with complete readings. **RAM** and **Disk** show physical RAM and local disk occupancy. **HBM** shows framebuffer occupancy on reporting GPUs. Totals sum bytes before computing percentages. A missing or zero capacity gives a gap.

**3 Network** separates physical network interfaces (**NIC**) from GPU interconnect traffic (**NVLink**). Down arrows show receive rates and up arrows show transmit rates, in bytes per second. In the grouped overview, NIC and NVLink each use a shared peak across directions and cluster pages. In fleet, single-cluster and focused views each summary row scales to its own visible peak. A missing rate shows `—`. An idle link with valid samples shows `0B/s`.

For **per-GPU NVLink**, select a GPU job, enable Network with **3** if hidden, and press **F**. The grid inside Network, below the host totals, shows each GPU’s total receive (↓) and transmit (↑) rates across its NVLinks. Both directions and all pages share a scale based on the highest rate in the displayed time window. Use **[** and **]** to page through GPUs. The labels match SM and HBM. On shared nodes the grid includes every GPU on the job’s hosts and the heading says **shared nodes**.

Both panels use the current cluster scope. Press **F** to see the selected job’s tasks and the hosts running them. Each physical host contributes once, including any other work on the same host. Panel **6 HBM** labels shared nodes as described below.

The [node query](src/sql/nodes.sql) reads RAM and disk gauges and the latest two network counters per host from `telemetry_v1.node_agent`. It divides the byte difference by elapsed time and discards counter resets, changed source identities and duplicate timestamps. NVLink uses DCGM’s per-GPU receive and transmit rates directly. Only reporting hosts contribute. On clusters without node-exporter telemetry, host RAM, disk and NIC readings stay unavailable. Task RAM, HBM and NVLink can still appear. The demo includes simulated host metrics.

## Try the focused view

Run `iristop --demo --focus`. The simulated pretrain job has 10 tasks and 60 fictional GPUs. Watch CPU task `07` spike when GPU `07.2` goes idle for 15 seconds every 32 seconds. The summary strip above each grid shows how much the job average conceals. Press `F` to return to the overview. Move between jobs with ↑ / ↓ and use `[` / `]` to page through larger grids.

Each CPU graph shows one running task’s usage relative to its request. Each SM graph shows the average fraction of active streaming multiprocessors on one GPU. Each HBM graph shows the fraction of that GPU’s framebuffer in use. Labels use a job-local node number ordered by the first running task on each node, then the DCGM GPU index. SM, HBM and NVLink share a single sample per GPU per poll. The histories follow task attempts and GPU UUIDs while you browse other jobs. Missing or ambiguous placement leaves a gap. If the GPU count is unchanged, the grid retains its last labels for up to eight missed polls, with no current reading. Live history starts at launch. Focusing never sends extra requests.

## Configuration

Use `iristop --print-config` to see the effective startup settings as TOML without contacting Iris. iristop reads these in order, with later settings taking precedence.

1. System defaults in `/etc/iristop/iristop.toml`.
2. User preferences in `$XDG_CONFIG_HOME/iristop/iristop.toml`, normally `~/.config/iristop/iristop.toml`.
3. Command-line options, including individual `--width` overrides.

Use `--config PATH` to replace both TOML files for one run. Widths merge by column. The column list replaces the previous list. Interactive changes stay in memory, so iristop leaves managed configuration files untouched. To preview changes offline, run `iristop --config ./iristop.toml --demo`.

This example uses [btop setting names](https://github.com/aristocratos/btop/blob/v1.4.8/src/btop_config.cpp#L70-L115) where the controls correspond. Use lowercase TOML booleans. The `proc_` options control the job table.

```toml
cluster = "demo-amber"
update_ms = 15000
vim_keys = true
clipboard = "auto"
shown_boxes = "cpu gpu0 gpu1 mem net capacity queue proc"
overview_mode = "clusters"
proc_sorting = "gpus"
proc_reversed = false
proc_tree = false
proc_filter = "gpus>=4"
focus = false
columns = ["name", "user", "band", "device", "gpus", "sm", "cpu", "mem", "hbm"]

[widths]
user = 20
```

- Omit `cluster` or use an empty string for all clusters. `update_ms` accepts 10,000 to 3,600,000 milliseconds. The CLI flag `--refresh` uses seconds.
- Set `overview_mode` to `"clusters"` (default), `"fleet"` for fleet totals, or `"jobs"` for per-job CPU, SM and HBM histories. In jobs mode, **a** switches between this layout and fleet totals. All modes use the same selected-job grids in focus.
- `shown_boxes` is a space-separated list of panels. Use `cpu` for CPU history, `gpu0` or `sm` for SM history, `gpu1` or `hbm` for HBM history, `mem` for memory and disk, `net` for network, `capacity` and `queue` for the summaries, and `proc` or `jobs` for the table. `focus` limits the heatmaps to the selected job and scopes physical readings to its hosts. Each number toggles one panel. Focus changes the contents of visible panels and preserves your selection of panels.
- `proc_sorting` takes an enabled column key. At startup and when you hide the sort column, sorting falls back to `gpus` if enabled or the first enabled column. `proc_reversed = true` changes descending order to ascending.
- `color_theme = "stylix"` searches for `stylix.theme` in the user's `iristop/themes` and `btop/themes` directories, then `/etc/iristop/themes`. A full file path also works. Use `"Default"` for the built-in palette or omit the setting to use the installed theme. Set `theme_background = false` for the terminal background.

## Keyboard

iristop follows [btop's Vim bindings](https://github.com/aristocratos/btop/blob/v1.4.8/src/btop_input.cpp#L205-L219) and, unless configured in iristop, reads `vim_keys` from `$XDG_CONFIG_HOME/btop/btop.conf` (usually `~/.config/btop/btop.conf`). If the setting is absent, iristop enables Vim keys. Override it with `--vim-keys` or `--vim-keys=false`. To toggle for the current session, press `o`, Tab, `v`, then Esc.

With Vim keys enabled, **j / k** move down / up, **h / l** cycle sort columns, and **g / G** jump to the first / last job. In a picker, press Tab first to use Vim navigation. Help moves from h to **H**. Arrow keys, ? and / work in both modes. Try `/gpus>=4` followed by Enter to see jobs using at least four GPUs.

The cluster and column pickers share a built-in fuzzy search. Type immediately to narrow the list. For example, `c` then `jd` finds `demo-jade`, and `o` then `hbm` finds the HBM column. Matches are highlighted. Use ↑ / ↓ or Ctrl-P / Ctrl-N to move, Backspace to edit, and Delete or Ctrl-U to clear the query. Tab switches between typing and navigation. The job filter keeps its column predicates.

| Key | Action |
| --- | --- |
| c | Choose a cluster for all panels. With an empty query, Home then Enter restores All clusters. |
| a | Toggle per-cluster and fleet totals in the all-cluster overview. |
| ↑ ↓, PgUp PgDn, Home End | Move the selection. A refresh keeps the same job selected when possible. |
| ← → and r | Cycle the enabled sort columns and reverse the order. Missing values sort last. |
| f or / | Edit the live filter. Enter applies. ↑/↓ recalls searches. Ctrl-G cancels. Esc or Delete in the list clears the current filter, including a startup filter. Navigation letters are literal while typing. |
| o or F2 | Choose columns. Move with ↑ ↓, resize with ← →, toggle with Space, sort by a column with Enter, close with Esc. |
| y | Copy the selected job’s full Iris ID in overview or focus, including the user and any child job path. |
| Enter | Inspect one job. Move between fields with ↑ ↓ or PgUp PgDn. Esc closes the popup. |
| ← → in Details | Scroll the selected value horizontally. Vim keys also support h and l. |
| y in Details | Copy the full selected value, including text outside the popup. |
| e and Space | Toggle the parent/child job tree and fold or unfold a branch. Sorting applies within each group. |
| + or =, − | Lengthen or shorten the update interval for this session. |
| 1, 5, 6 | Toggle CPU, SM and HBM histories independently. |
| 2, 3, 4 | Toggle memory and disk, network and the job list. |
| 7, 8 | Toggle cluster capacity and the priority queue independently. |
| u | Cycle the queue between band, user × band, and jobs by longest wait. |
| w | Switch the queue between current waits and starts over the last hour. |
| , and . | Previous and next summary page when rows overflow. |
| F | Toggle focused task, GPU and host histories, including per-GPU NVLink when panel 3 is visible. |
| [ and ] | Page through cluster histories or focused graphs. |
| ? or F1 | Open Help. Use the same navigation keys as the job list to scroll. Esc closes it. |
| q or Ctrl+C | Quit from the list. Ctrl+C works in any mode. |

Both **y** shortcuts use the same clipboard settings. With `clipboard = "auto"` (default), local sessions try `wl-copy` on Wayland, `xclip` or `xsel` on X11, or `pbcopy` on macOS. The Linux Nix package includes `wl-copy` and `xclip`. SSH sessions and sessions without a working desktop helper send [OSC 52](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) to the terminal. “Sent to terminal” means the request was written. The terminal and any [multiplexer](https://github.com/tmux/tmux/wiki/Clipboard) must permit clipboard writes. iristop never reads the clipboard.

Set `clipboard = "osc52"` to always target the terminal, for example when attaching remotely to a local tmux session. Set `clipboard = "system"` to use only the desktop of the machine running iristop. Both settings work in `programs.iristop.settings`.

The header shows the selected interval. Press `+` or `=` for less frequent updates and `-` for more frequent updates. Live steps are 10, 15, 30, 60, 120, 300, 600, 900, 1800 and 3600 seconds. The demo starts at one second and also offers two and five seconds. Changes apply to the current wait and leave existing samples intact. Each graph column represents one sample, so the time between columns can vary.

The table keeps the sort field and prioritizes resource readings in narrow terminals. Use `--columns` to choose a startup order. User defaults to 16 cells. Set a startup width with `--width user=24`, or repeat the flag for other columns. Widths range from the header length to 128 cells. Job uses spare space unless you set its width explicitly. Changes in the options menu last until exit.

## Job filters

Press **/** or **f** to edit the current query in place. Use ←/→ to move, Ctrl-←/→ or Alt-B/F to jump words, Home/End or Ctrl-A/E for the ends, Backspace/Delete to remove characters, Ctrl-W to delete the previous word, Ctrl-K to cut to the end and Ctrl-U to clear. Ctrl-G cancels in either key mode. With Vim keys disabled, Esc also cancels.

With Vim keys enabled, the prompt starts in Insert mode (`[I]`). Esc switches to Normal mode (`[N]`), where **h/l**, **b/w** and **0/$** move, **x** deletes a character and **D** deletes to the end. Use **i/a** to insert before/after, **I/A** for the ends, or **s/C** to change one character or the remainder. Esc in Normal mode cancels. This is a small subset of Vim editing.

Use **↑/↓** or **Ctrl-P/N** for older/newer queries. In Normal mode **k/j** do the same. Moving down past the newest query restores your draft and cursor. If the editor already contains the newest query, ↑ skips it. Recall previews matches immediately. Only Enter saves a valid, nonblank query.

Recent searches can contain private names. iristop stores the last 100 distinct queries, newest first, in `$XDG_STATE_HOME/iristop/search_history` (default `~/.local/state/iristop/search_history`). Demo mode uses `demo_search_history` in the same directory. Unix files use mode `0600` and must be regular files. The editor refuses symlinks. A failed save leaves the query in memory and retries on the next accepted query. Queries over 4096 bytes or containing control characters are skipped. Set `search_history = false` to keep history in memory only. Snapshots and configuration printing never access search history.

Filter terms are case-insensitive and separated by spaces. All must match. A plain term searches every field, including hidden columns. Use `user:ada` for a substring, `cluster=demo-amber` for an exact match, `band!=batch` to exclude batch jobs while keeping jobs with unknown bands, or `sm:?` for a missing reading. Numbers accept `=`, `!=`, `<`, `<=`, `>`, `>=`. Compare unrounded values with expressions such as `elapsed>2h cpu<20% gpus>=4`. Elapsed units are seconds by default, or s, m, h and d.

Prefix a term with `!` for a regular expression, following [btop’s convention](https://github.com/aristocratos/btop/blob/v1.4.8/src/btop_shared.cpp#L165-L180). Press `/` or `f` and try these filters in the demo.

- `!train|rollout` searches all fields for either pattern.
- `user:!ada|kai` searches only usernames for either substring.
- `user:!^(ada-lovelace|kai_w)$ gpus>=4` selects either exact username and requires at least four GPUs.

Patterns use [Rust regex syntax](https://docs.rs/regex/latest/regex/#syntax) and match the full, untruncated field text. Use `\s` for whitespace inside a pattern and `(?-i)` to enable case sensitivity. An invalid pattern shows an error and keeps the last valid results while you edit. Cancel restores the original filter and selection if the job is still present. The same syntax works with `proc_filter` and `--filter`. Quote shell arguments with single quotes, as in `iristop --demo --filter 'user:!^(ada-lovelace|kai_w)$'`.

## What the numbers mean

The live client sends four read-only SELECT queries through the Iris dashboard’s Finelog StatsService.Query Connect JSON API, decodes Arrow IPC responses and reads controller summaries from the same hub. The validated hub label fills in missing cluster names. All filters and sorting run locally. There are no per-job calls, admin operations, direct spoke connections or workload controls.

| Default column keys | Source and meaning |
| --- | --- |
| `name user cluster` | [Job inventory](src/sql/jobs.sql) from Finelog's `iris.controller_db__jobs`. User is the friendly owner, cluster is the executing cluster. |
| `band device` | `iris.controller_db__job_config.priority_band` and the requested accelerator kind and type. The device column distinguishes CPU, GPU and TPU. Tracking tags have separate semantics. |
| `elapsed retries` | Time since the job started. Retries sum the latest zero-based attempt ID per task, including reattempts after preemption. An incomplete set of attempts gives an unknown retry count. |
| `nodes gpus` | Distinct node names or worker IDs from the latest running attempts in `iris.controller_db__task_attempts`. GPU count is requested GPUs per task times running tasks. Pending jobs can request GPUs while using zero. |
| `cpu mem` | [Latest task samples](src/sql/tasks.sql) from `iris.task`. Sum CPU millicores and memory MiB across running tasks, then divide by their total CPU and RAM requests. Values can exceed 100%. |
| `sm hbm` | [DCGM readings](src/sql/nodes.sql) from `telemetry_v1.node_agent`. SM is 100 times the mean `gpu_sm_active_ratio` (DCGM SM_ACTIVE) across GPUs on the job’s hosts. HBM is summed framebuffer bytes used divided by summed total bytes. |

Optional keys are `id parent state backend category tasks running cores ram peak submitted copy busy`. Cores and RAM (GiB) are requests per task. Peak sums the individual reported memory peaks in GiB, which may occur at different times. Submitted is Unix milliseconds. Category comes from job tracking tags. **Busy** measures the percentage of time that a GPU runs kernels (`gpu_utilization_percent`, as in nvidia-smi). A kernel using just a few SMs can keep the GPU busy. The Iris node agent publishes SM activity separately. If profiling is unavailable, SM stays blank. **Copy** is the separate DCGM memory activity percentage, `gpu_memory_copy_utilization_percent`. Neither memory metric measures throughput in bytes per second.

The header weights each reporting GPU equally. Its GPU coverage can differ from the allocation count because idle devices contribute readings and some nodes lack telemetry. Job readings require fresh task and device samples. A missing reading, stale placement or more GPU claims than observed devices gives `—`. A gap in a chart is `·`.

**`* = shared`** appears at the right of the footer only when a visible reading is starred. The marker applies to SM, HBM, Busy and Copy in Jobs and to the SM and HBM graphs in job views. If a job requests only some GPUs on any of its nodes, these readings cover **all GPUs on all of its nodes**, including idle devices and other jobs. For example, a job using four GPUs on an eight-GPU node can show `4` under GPUs and `64%*` under SM. The 64% is the average across all eight. Iris reports GPU UUIDs without the task assignments needed to isolate the job’s four devices. CPU and Mem still measure the job’s own tasks.

Focus labels these grids **shared nodes** and stars both the summary and each GPU’s SM and HBM percentages. Numeric filters and sorting use the underlying percentages. Filter with `sm:*` to find starred SM readings.

## Freshness and coverage

- The background thread issues two sequential metrics queries, then waits 15 seconds by default. `--refresh` accepts 10 to 3600 seconds. Each query covers the last 120 seconds. The charts retain the last 180 successful polls in memory, newest on the right. Several polls may see the same forwarded sample.
- A third query on startup and at most once per 90 seconds caches the inventory. It checks for a root heartbeat in `iris.task_state` within three minutes, then selects the latest job and attempt records from a 37-day window, following the longer lookback in the Iris observability examples. This excludes stale historical rows whose final update never arrived. Jobs or placements older than the window and clusters with delayed forwarding can be missing. Finelog is eventually consistent and the reads are separate snapshots.
- At startup and at most once per minute, iristop reads `ControllerService.ListPeers` and `ListBackends` for the hub. It keeps all scopes available even when started with `--cluster`. It sums free and total amounts on reachable GPU backends with availability version 2 or 3 observed within 120 seconds. Missing or inconsistent reports show `—`. The footer marks totals partial when a controller list call fails or a displayed cluster lacks capacity data. SM and HBM reuse the faster metrics queries.
- On that same schedule, [the queue query](src/sql/queue.sql) uses each cluster’s latest heartbeat from the past three minutes. It reconstructs pending tasks, retries and wait ages as of that heartbeat using up to 37 days of history. It withholds current waits if the task counts still disagree with the cluster rollups. Only reporting clusters contribute. Recent starts use `started_at` in the job history. For the all-cluster handoff count, one `ListJobs` page of pending jobs is checked for `PEER_STATUS_PENDING_SCHEDULING`. If the page is incomplete (over 500 jobs), the count stays unknown. Summary age measures time since the last fetch. Each sparkline point represents one summary refresh.
- The Iris job keys include cluster and submission times. Task samples must match the attempt number and fall after its start. The hub clock determines sample freshness. Each query is capped at 50,000 rows and 64 MiB across the fleet. A failed or oversized summary read leaves its fields unavailable. If an inventory or metrics query fails or exceeds a cap, even with a cluster filter, the UI marks the previous frame stale and retries with exponential backoff.
- The CLI does no writing on the hub. Credentials and telemetry history stay in memory. Accepted search queries are stored locally by default. Live output can contain job and user names. The output of `--print-config` includes any configured hub and cluster names. Use demo mode for public captures.

## Themes and Nix

Pass `--theme path/to/file.theme` to override `color_theme`. With neither option set, install a theme at `$XDG_CONFIG_HOME/iristop/theme.theme` (default `~/.config/iristop/theme.theme`) or `/etc/iristop/theme.theme`, in that order. The [btop theme format](https://github.com/aristocratos/btop/blob/v1.4.8/themes/adapta.theme) accepts quoted `#RRGGBB`, two-digit gray, decimal RGB and an empty background for transparency.

```ini
theme[main_bg]=""
theme[main_fg]="#e0e6f0"
theme[proc_box]="110 210 187"
theme[cpu_start]="#4781cc"
theme[cpu_mid]="#58d9c6"
theme[cpu_end]="#ffca60"
```

GPU colors default to the CPU colors. Set `gpu_box` and `gpu_start`, `gpu_mid`, `gpu_end` for separate colors. The table uses the `process` gradient. Unused btop colors are accepted.

The flake exposes `packages.default`, `devShells.default`, `nixosModules.default` and `homeManagerModules.default`. See [Nix setup](nix/README.md) for full examples. With Stylix already managing btop, add this to the Home Manager module in which your flake inputs are available.

```nix
{
  imports = [ inputs.iristop.homeManagerModules.default ];
  programs.iristop = {
    enable = true;
    theme = config.programs.btop.themes.stylix;
    settings = {
      hub_host = "iris.example.org";
      hub_cluster = "demo-hub";
      vim_keys = config.programs.btop.settings.vim_keys or true;
      theme_background = config.programs.btop.settings.theme_background or true;
      proc_sorting = "gpus";
      widths.user = 20;
    };
  };
}
```

## Development

```sh
nix develop
cargo test --locked
cargo clippy --all-targets -- -D warnings
cargo fmt --check
nix flake check
```

The flake checks build the package, run Rust tests, exercise the queue SQL in DuckDB against synthetic task transitions, compare module theme outputs and render a packaged demo. The tests need no login. All fixture values are synthetic. The three `fixtures/recorded-*.json` files preserve the field names and types of recorded API responses. The Arrow streams were rebuilt from scratch with fictional rows. The remaining fixtures cover multi-job joins, missing data and the demo.
