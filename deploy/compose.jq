# The list of what deploy/compose.yaml says. It prints one line for each thing that is not as the
# list has it: a key or a setting that is missing, one that differs, and one that the list does not
# name, whatever it is. No line means that the file says this and nothing else.
#
#   jq -r --arg by file -f compose.jq       the file itself, as a YAML reader takes it
#   jq -r --arg by compose -f compose.jq    what "docker compose config --format json" prints
#
# deploy/try.sh does the first, and deploy/real/run.sh the second.

# ---- The list ----

# Every service: nothing of its own file system can be written, it has no capability and can gain
# none, no core dump, and it starts again unless a person has stopped it.
def every: {
  read_only: true,
  cap_drop: ["ALL"],
  security_opt: ["no-new-privileges:true"],
  ulimits: {core: 0},
  restart: "unless-stopped"
};
# As much swap as memory means none.
def memory($mb): {mem_limit: ($mb * 1048576), memswap_limit: ($mb * 1048576)};
# Files of 10 MB each.
def log($files): {logging: {driver: "json-file", options: {"max-size": "10m", "max-file": $files}}};
# What .env says, or nothing.
def settings($names): [$names[] | {(.): "${\(.):-}"}] | add;
# A folder of the machine. Docker makes none of them but those that say so.
def folder($source; $target; $made): {($target): {type: "bind", source: $source, bind: {create_host_path: $made}}};
def folder($name; $target): folder("/var/lib/rusterisk/\($name)"; $target; false);
# A volume at the one that it belongs to, and at whoever else connects there or reads it.
def own($volume; $target): {($target): {type: "volume", source: $volume}};
def others($volume; $target): {($target): {type: "volume", source: $volume, read_only: true, volume: {nocopy: true}}};
def only_read: with_entries(.value.read_only = true);
def in_memory($user): {driver: "local", driver_opts: {type: "tmpfs", device: "tmpfs", o: "size=64k,mode=755,nosuid,nodev,noexec,uid=\($user),gid=\($user)"}};
# A bridge with its fixed network, which no phone is on.
def bridge($net): {driver: "bridge", ipam: {config: [{subnet: $net}]}};
def of_a_front($net): bridge($net) + {driver_opts: {"com.docker.network.bridge.enable_ip_masquerade": "false"}};

# The keys of the server. Each is one file in /etc/rusterisk, and never the folder.
def keys_of_the_server: {
  "apns-key": "apns-key.p8", "fcm-key": "fcm-key.json", "smtp-password": "smtp-password", "smtp-ca": "smtp-ca.pem"
};

# A front. It asks for no name, so it gets no name server.
def front($name; $user; $files): every + memory(128) + log($files) + {
  image: "${\($name | ascii_upcase)_IMAGE}",
  user: "\($user):\($user)",
  networks: [$name],
  dns: ["127.0.0.1"],
  pids_limit: 64,
  cpus: 1,
  volumes: (
    (folder("tls/\($name)"; "/tls") | only_read)
    + others($name; "/run/\($name)")
    + own("problem-\($name)"; "/problem")
  )
};

def list: {
  name: "rusterisk",
  services: {
    engine: (every + memory(512) + log("3") + {
      image: "${ENGINE_IMAGE}",
      user: "10002:10002",
      network_mode: "host",
      pids_limit: 64,
      oom_score_adj: -900,
      environment: ({RUSTERISK_PLACE: "${RUSTERISK_PLACE:?office or cloud}"} + settings([
        "RUSTERISK_LOCAL_NETS", "RUSTERISK_ADDRESS", "RUSTERISK_LISTEN", "RUSTERISK_EXTERNAL_ADDRESS",
        "RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN", "RUSTERISK_MOST_MINUTES_A_DAY",
        "RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY", "RUSTERISK_MACHINE", "RUSTERISK_PHONES_NAME",
        "RUSTERISK_VOICEMAIL_MB", "RUSTERISK_LOG"
      ])),
      volumes: (
        folder("engine"; "/var/lib/engine")
        + folder("/var/lib/rusterisk/voicemail"; "/voicemail"; true)
        + (folder("/run/rusterisk"; "/run/rusterisk"; true) | only_read)
        + own("run"; "/run/engine")
        + own("phones"; "/run/phones")
        + own("apps"; "/run/apps")
      )
    }),
    phones: (front("phones"; 10004; "5") + {
      oom_score_adj: -900,
      environment: settings(["RUSTERISK_PHONES_NAME"])
    }),
    web: (front("web"; 10003; "3") + {
      oom_score_adj: 300,
      environment: settings(["RUSTERISK_NAME", "RUSTERISK_PHONES_NAME"])
    } | .volumes += others("apps"; "/run/apps")),
    server: (every + memory(512) + log("3") + {
      image: "${SERVER_IMAGE}",
      user: "10001:10001",
      networks: ["server"],
      pids_limit: 1024,
      cpus: 1,
      cpu_shares: 256,
      oom_score_adj: 500,
      environment: settings([
        "RUSTERISK_NAME", "RUSTERISK_PHONES_NAME", "RUSTERISK_URL", "RUSTERISK_WS_URL",
        "RUSTERISK_TIMEZONE", "RUSTERISK_EXTERNAL_ADDRESS", "RUSTERISK_MOST_MINUTES_A_DAY",
        "RUSTERISK_WARNING_MAIL", "RUSTERISK_MAIL_FROM",
        "RUSTERISK_SMTP_SERVER", "RUSTERISK_SMTP_TLS", "RUSTERISK_SMTP_USER",
        "RUSTERISK_SMTP_PASSWORD_FILE", "RUSTERISK_SMTP_CA_FILE", "RUSTERISK_APNS_KEY_FILE",
        "RUSTERISK_APNS_KEY_ID", "RUSTERISK_APNS_TEAM_ID", "RUSTERISK_APNS_APP_ID",
        "RUSTERISK_FCM_KEY_FILE", "RUSTERISK_ADMINS_PLAY_VOICEMAIL", "RUSTERISK_VOICEMAIL_DAYS",
        "RUSTERISK_VOICEMAIL_MB", "RUSTERISK_START_EMPTY", "RUSTERISK_LOG"
      ]),
      volumes: (
        folder("server"; "/data")
        + (folder("/var/lib/rusterisk/voicemail"; "/voicemail"; true) | only_read)
        + (folder("trial"; "/trial") | only_read)
        + (folder("/run/rusterisk"; "/run/rusterisk"; true) | only_read)
        + own("web"; "/run/web")
        + others("run"; "/run/engine")
        + others("problem-phones"; "/problem/phones")
        + others("problem-web"; "/problem/web")
        + (folder("certificates-state"; "/certificates-state") | only_read)
      ),
      secrets: (keys_of_the_server | keys_unsorted)
    } | .logging.options.mode = "non-blocking")
  },
  networks: {phones: of_a_front("198.18.0.0/28"), web: of_a_front("198.18.0.16/28"), server: bridge("198.18.0.32/28")},
  volumes: {
    run: in_memory(10002),
    phones: in_memory(10002),
    web: in_memory(10001),
    "problem-phones": in_memory(10004),
    "problem-web": in_memory(10003),
    apps: in_memory(10002)
  },
  secrets: (keys_of_the_server | with_entries(.value = {file: "/etc/rusterisk/\(.value)"}))
};

# ---- One form for what is written and for what Compose prints ----

# 512m, and the same in bytes, as a number or as text.
def bytes:
  if type == "number" then .
  elif type == "string" and test("^[0-9]+$") then tonumber
  elif type == "string" and test("^[0-9]+[kmgKMG][bB]?$") then
    (capture("^(?<n>[0-9]+)(?<unit>[kmgKMG])") | (.n | tonumber) * {k: 1024, m: 1048576, g: 1073741824}[.unit | ascii_downcase])
  else . end;
# One number for both limits, as it is written, where Compose prints the two.
def one_limit: if type == "object" and .soft == .hard then (.soft // 0) else . end;
# A key of a service as its name, where Compose prints the name and the place that it has anyway.
def as_a_name:
  if type == "object" and (keys - ["source", "target"]) == [] and (.target // "/run/secrets/\(.source)") == "/run/secrets/\(.source)" then .source else . end;
# The mounts by their place in the container, and the networks of a service as names in order,
# where nothing stands below a name. What stands there stays, and the comparison finds it.
def service:
  (if has("mem_limit") then .mem_limit |= bytes else . end)
  | (if has("memswap_limit") then .memswap_limit |= bytes else . end)
  | (if (.ulimits | type) == "object" then .ulimits |= with_entries(.value |= one_limit) else . end)
  | (if (.networks | type) == "object" and all(.networks[]; . == null or . == {}) then .networks |= keys elif (.networks | type) == "array" then .networks |= sort else . end)
  | (if (.volumes | type) == "array" and all(.volumes[]; type == "object" and has("target")) then .volumes |= (map({(.target): del(.target)}) | add // {}) else . end)
  | (if (.secrets | type) == "array" then .secrets |= map(as_a_name) else . end);
# Compose gives each network, each volume and each key the name of the project in front of its own.
def named($project): with_entries(.key as $own | .value |= ((. // {}) | if .name == "\($project)_\($own)" then del(.name) else . end));
# It prints "null" and "{}" for what is not there.
def without_nothing: walk(if type == "object" then with_entries(select(.value != null and .value != {})) else . end);
def plain:
  .name as $project
  | (if (.services | type) == "object" then .services |= with_entries(.value |= (if type == "object" then service else . end)) else . end)
  | (if (.networks | type) == "object" then .networks |= named($project) else . end)
  | (if (.volumes | type) == "object" then .volumes |= named($project) else . end)
  | (if (.secrets | type) == "object" then .secrets |= named($project) else . end)
  | without_nothing;

# What the list says once .env is read: the value of a line, or nothing.
def filled: walk(if type == "string" and test("^\\$\\{[A-Z_]+(:[-?][^}]*)?\\}$") then ($ENV[capture("^\\$\\{(?<name>[A-Z_]+)").name] // "") else . end);

# ---- The comparison ----

def leaves($at):
  if type == "object" and length > 0 then to_entries[] | .key as $key | .value | leaves($at + [$key])
  else {key: ($at | join(" > ")), value: .} end;
def flat: [leaves([])] | from_entries;
# Whether Docker makes a folder that is missing: Compose leaves that out where it is what Compose
# itself would do, and which that is differs between its versions. So what Compose prints can only
# contradict the list there. That each mount says it in writing is held on the file.
def may_be_left_out: $by == "compose" and (.key | endswith(" > bind > create_host_path"));

(plain | flat) as $is
| (list | (if $by == "compose" then filled else . end) | flat) as $ought
| (
    ($ought | to_entries[] | .key as $key | select($is | has($key) | not) | select(may_be_left_out | not)
      | "\($key) is not there, and the list has \(.value | tojson)"),
    ($ought | to_entries[] | .key as $key | select($is | has($key)) | select($is[$key] != .value)
      | "\($key) is \($is[$key] | tojson), and the list has \(.value | tojson)"),
    ($is | to_entries[] | .key as $key | select($ought | has($key) | not)
      | "\($key) is \(.value | tojson), and the list does not name it")
  )
