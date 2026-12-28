# Bots

A bot is an automated account that a member makes on the account page (under Bots) and answers
for. It has no password and can't sign in. It is run only through the API, with its key.

- Its key is shown once, when it is made. "New key" replaces it and removes the bot's computers.
- It can only do what it was made for. Anything else is refused.
- It starts with 0 credits. The admin adds credits, or makes it unlimited.
- What it adds counts against its manager's storage. Lending between a manager and their own bots
  earns no credits.
- Each member can have 5.

Send the key with every request, on the same address you open AlignLyrics with:

    KEY=alb_...
    SERVER=http://192.168.0.10:8317
    curl -H "Authorization: Bearer $KEY" $SERVER/api/bot/me

`/api/bot/me` answers with the bot's name, description, manager, uses and credits. Errors are plain
text: 401 the key doesn't work, 402 not enough credits, 403 the bot isn't made for that.

In the addresses below, `{song}` is the `file` from `/api/songs`, percent-encoded.

| Used for | Requests |
| --- | --- |
| Read the library and lyrics | `GET /api/songs`, `GET /api/songs/{song}/lyrics`, `/ttml`, `/generated`, `/timing`, `/enhanced`, `/art`, `/translations`, `/translations/{lang}`, `GET /api/details`, `/api/details/all` |
| Add songs and lyrics | `GET /api/search?q=...`, `POST /api/import` with `{"id": "..."}` from the search, `PUT /api/files/{name}` with the file as the body (audio must be .opus) |
| Time lyrics | `POST /api/songs/{song}/align`, `GET /api/job?song={song}`, `DELETE /api/job?song={song}`, `GET`/`POST /api/songs/{song}/elsewhere` (free, when already synced) |
| Make karaoke tracks | `POST /api/songs/{song}/karaoke`, `GET /api/job?song={song}&karaoke=true`, `GET /api/songs/{song}/instrumental`, `/vocals` |
| Make lyrics videos | `POST /api/exports`, `GET /api/exports`, `GET`/`DELETE /api/exports/{id}`, `GET /api/videos`, `GET /api/videos/{id}`, `PUT /api/videos/{id}/shared` with `{"on": true}` |
| Share computers | see below |

A video is asked for with what the Create page sends, for example
`{"song": "Artist - Title.opus", "format": "story", "first": 0, "last": 7, "brand": true, "title": "Title"}`,
where `first` and `last` are line numbers.

## Sharing computers

On the computer to lend, download the helper for it (from any account page), then start it with the
bot's key in the environment:

    ALIGNLYRICS_BOT_KEY=alb_... ./alignlyrics-helper helper --server https://music.example.com

On Windows, in PowerShell:

    $env:ALIGNLYRICS_BOT_KEY = "alb_..."
    .\alignlyrics-helper.exe helper --server https://music.example.com

It adds the computer to the bot and switches lending on. If the same PC also runs a helper for a
person, give one of them another `--port`.

The bot then manages it: `GET /api/computers`, `DELETE /api/computers/{id}`, and
`PUT /api/computers/{id}` with `{"name": "Rack 1", "on": false, "specs": false, "tasks": 0}`
(`tasks` is jobs at once, 0 for automatic).
