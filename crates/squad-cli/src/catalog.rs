//! squad's own commands an app may call, listed by `squad commands --json` with `source: "squad"`.
//! docs/integrations/app-contract.md gives each one's arguments and output.

/// (name, argument hint, description)
pub const CLI: &[(&str, &str, &str)] = &[
    (
        "status",
        "[<project>] [--json]",
        "Projects, leads and workers",
    ),
    (
        "snapshot",
        "--json",
        "Every project, lead, card, queue, ask and thread head in one call",
    ),
    (
        "lead-chat",
        "<project> [--json]",
        "The id of the project's lead chat thread; the first call picks or creates it",
    ),
    ("queue", "[--json]", "The queue of every project"),
    (
        "queue move",
        "<project> <key> --top|--before <key>|--after <key> [--json]",
        "Move a card in a project's queue",
    ),
    ("needs-you", "[--json]", "The owner's open asks"),
    (
        "answer",
        "<feed-id> <text> [--via cli|cockpit|chief]",
        "Answer an ask",
    ),
    (
        "decide",
        "<id> approve|reject|rework|defer [words]",
        "Decide a waiting card",
    ),
    (
        "start",
        "<project> [--repos <a,b>] [--fresh [--why <text>] [--session <id>]]",
        "Start a project's lead; --fresh replaces a degraded lead with a new session",
    ),
    ("stop", "<project>", "Stop a project's lead"),
    (
        "now",
        "<project> [<text> | --clear]",
        "Set the lead's one-line status; no text shows it, --clear clears it",
    ),
    (
        "model",
        "<project> [<model>] [--effort <e>] [--runner <r>] [--workers <n>]",
        "A lead's model, effort and workers",
    ),
    ("rename", "<project> <name>", "Rename a project"),
    ("archive", "<project>", "Archive a project"),
    ("unarchive", "<project>", "Restore an archived project"),
    ("tell", "<project> <text>", "Send a line to a lead"),
    (
        "post",
        "<project> <thread> <text> [--attach <file>]",
        "Post to a thread",
    ),
    (
        "read",
        "<project> <thread> [<message>]",
        "Mark a thread read up to a message",
    ),
    (
        "unread",
        "<project> <thread> <message>",
        "Mark a thread unread from a message on",
    ),
    (
        "react",
        "<project> <thread> <message> <👍|👎>",
        "React to a message",
    ),
    ("resolve", "<project> <thread>", "Resolve a thread"),
    (
        "settle",
        "<project> <thread>",
        "Hide a thread's asks until something new arrives",
    ),
    (
        "snooze",
        "<project> <thread> [<until>]",
        "Hide a thread from the owner's inbox until a time",
    ),
    (
        "schedule",
        "<project> add <when> <text> | list | rm <id>",
        "Messages squad posts at a time",
    ),
    (
        "channel",
        "<name> [--responder <project>] [<instruction>] [--json]",
        "Open a channel, read or set its default responder",
    ),
    (
        "show",
        "<project> [<card>] --json",
        "A project's config, or a card's merge request review from the last read",
    ),
    (
        "ship",
        "<project> <run>",
        "Merge a run when the repo's rules allow it",
    ),
    (
        "update",
        "[--check] [--json] [--source <git url>]",
        "Install the newest squad",
    ),
    (
        "card",
        "new|edit|archive|rm|list|show <project> [<key>] [--<field> <v>]... [--body-file <f>] [--archived|--all] [--json]",
        "Write, change, archive, delete and read a project's cards",
    ),
    (
        "chief ask",
        "<text> [--json]",
        "Ask the chief about squad; it may draft messages to leads",
    ),
    (
        "chief send",
        "<draft-id> [--json]",
        "Send a chief draft to its lead",
    ),
    ("sources", "<project> --json", "Where a project's cards come from"),
    ("doctor", "[--json]", "Check the machine file and installed jobs"),
    (
        "chief goals",
        "[<text> | --clear] [--json]",
        "Show or set the chief's goals (owner only to set)",
    ),
    (
        "chief memory",
        "[--forget <n> | --forget-id <id> | --clear] [--json]",
        "Show the chief's memory (owner only to edit)",
    ),
    (
        "chief wake",
        "[--json]",
        "Run the chief's heartbeat once",
    ),
    (
        "inbox",
        "<project> [--json]",
        "The messages sent to a project's lead; --json lists them without marking them read",
    ),
    (
        "history",
        "<project> <thread> [--since <n>] [--json]",
        "The events of one thread or card",
    ),
    (
        "lead-live",
        "<project> [--json]",
        "The lead's current turn as steps and the reply so far, read from its transcript",
    ),
    (
        "chief history",
        "[--since <n>] [--json]",
        "The chief's conversation and its drafts",
    ),
    (
        "chief status",
        "[--json]",
        "The chief's switches from machine.yaml",
    ),
    (
        "commands",
        "--json",
        "Slash commands and squad's own commands",
    ),
];
