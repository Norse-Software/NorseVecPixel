# AI pictures

Layer > AI Image opens the AI window in every persona. It uses an AI service of your choice with your own key ("bring your own key"); nothing is sent until you press **Send**.

## Service and key

Choose the service, its address and the model at the top of the window, then type your key and press **Save key**. The window says where keys are kept: in the system keyring when one runs, otherwise only for this session. **Remove key** forgets it. What a service can do decides which buttons below are active; a greyed button says why in its tooltip.

## What it can do

- **Generate**: makes a picture from the text you write and places it as a new layer ("AI image"), or into a selected picture frame.
- **Remove background of the selected layer**: the answer becomes a layer mask, so nothing is lost and the mask can be edited or deleted.
- **Describe the selected layer** or **the whole picture**: the answer opens in a window you can copy from (for alt text or a file name). The document is not changed.
- **Change a picture**: edit the selected layer by an instruction, fill or erase what is selected, make the selected layer bigger (upscale) or extend it beyond its edges. The answer is always a new layer over the part that was sent; a fill or erase also gets a mask from the selection, so only the selected area is replaced.

## While a request runs

A card shows the service and host, the model, what is being done, the text that was sent and how long you have waited. **Cancel** stops waiting at once: nothing that arrives later is used. The service may still finish, and bill, a request it already received, so cancelling is not a refund.

## Variations

Next to **Generate...** a **Variations** number (1 to 4, default 1) asks for several pictures with one confirmation. The confirmation window says how many requests it will send; each is a separate request that the service may bill separately, so four variations can cost about four times as much as one. Every answer becomes its own layer ("AI image 1", "AI image 2" ...) and all of them are one undo step. If some requests fail, the rest still arrive and the status bar says how many.

## History

The **History** section lists the last 50 requests, newest first: service, model, kind, time, how it ended (done, failed, cancelled), the text and a small thumbnail of the result. **Reuse prompt** puts the text back in the prompt box. **Place again** puts a result in the document as a new layer; it works for results made in this session only, because the pictures themselves are not saved, only their thumbnails (at most 128 pixels). **Delete** and **Clear history** forget entries. The list is kept in the program's configuration folder (`ai-history.json`); it never holds a key.

## Prompt library

The **Prompt library** section keeps named prompts (up to 100, each up to 4000 characters) in `ai-prompts.json` in the configuration folder, for every document. Type a name and press **Save the prompt above** to keep the text in the prompt box. Pick a saved prompt to **Insert in the prompt** (added on a new line), **Delete prompt**, or give it a new name with **Rename to the name below**. Saving under a name that exists, in any letter case, replaces that prompt.

Agents can read and change both lists with `ai_history_list`, `ai_history_delete`, `ai_prompt_list`, `ai_prompt_save` and `ai_prompt_delete`, and ask for variations with the `count` setting of `ai_generate_image`; sending still needs your Send.

## What is sent

Before anything leaves the program a confirmation window shows the service, its host, the model, the text and a small picture of exactly what is sent (only the layer or the part of the page that is needed). **Cancel** sends nothing. Every result is one undo step.

Agents connected through the [agent API](topic:agent-api) can prepare the same requests; you still press Send yourself.
