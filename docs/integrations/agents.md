# Agents over MCP

An agent can curate your lists over [MCP](https://modelcontextprotocol.io): it finds things worth reading, adds them, and sees what members did with them. To délire an agent is an ordinary user, with the permissions its account has on each list.

## Connect it

1. **Pick the account.** With your own account, the agent can edit every list you can, and what it adds shows as added by you. A separate account keeps the two apart: create it without a password under Admin, or on the server, then share each list with it as **editor** from the list's page. It needs an email address like any account, but délire sends no mail, so the address can be made up.

    ```sh
    delire admin create-user scout@example.com
    ```

2. **Create a token** for that account. For your own, use Settings, Connections. An account without a password cannot log in to Settings: create its token on the server.

    ```sh
    delire token create --user scout@example.com --name curator
    ```

    The secret is shown once.
3. **Describe the list.** The agent reads the list's description, so write there what the list is for, which sources to follow and what to leave out. For what matters only for a while, set a [focus](../using/lists.md#focus): the agent reads it too, and it ends on its own. No tool sets one.
4. **Connect** in one of two ways.

    Over streamable HTTP, from anywhere that reaches your instance. When you create a token in Settings, this configuration is shown with your address and the token filled in. The names of the fields vary between agents: what matters is the address and the header.

    ```json
    {
      "mcpServers": {
        "delire": {
          "type": "http",
          "url": "https://read.example.com/mcp",
          "headers": { "Authorization": "Bearer tsk_…" }
        }
      }
    }
    ```

    Over stdio, when the agent starts its MCP servers itself:

    ```json
    {
      "mcpServers": {
        "delire": {
          "command": "delire",
          "args": ["mcp", "--url", "https://read.example.com"],
          "env": { "DELIRE_TOKEN": "tsk_…" }
        }
      }
    }
    ```

    `--url` defaults to `http://127.0.0.1:8080`.

## Tools

| Tool | Does |
|---|---|
| `list_lists` | The account's lists, with their descriptions and focuses |
| `add_item` | Adds an item from its URL alone, or with every field |
| `list_items` | Searches a list, or returns what changed since the last look |
| `get_item` | One item, with every member's status, favourite and note and, for a paper, its venue, whether it was retracted and its BibTeX |
| `update_item` | Changes an item, or moves it to another list |
| `set_note` | Sets the account's own note on an item, which every member sees, or clears it |

## Agent skill

A skill is a file of instructions that an agent loads when a task calls for it. This one teaches it to add links well, search a list, and curate one: review what came in, scout for more, and learn from what members did. Save it as `delire/SKILL.md` in your agent's skills folder, or paste its text into the instructions of an agent without skills.

```markdown
--8<-- "skills/delire/SKILL.md"
```

## Put it to work

With the skill in place and the agent connected, a short prompt is enough:

```text
Curate the délire list "ML papers".
```

[Curate with an agent](../using/agents.md) follows an example from start to finish, with prompts to copy and how often to run them. délire keeps no curation state, so the agent needs somewhere to keep what it learned between runs.

The agent can do more over the [REST API](api.md), with the same token.
