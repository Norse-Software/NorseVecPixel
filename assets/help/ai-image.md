# AI pictures

Layer > AI Image opens the AI window in every persona. It uses an AI service of your choice with your own key ("bring your own key"); nothing is sent until you press **Send**.

## Service and key

Choose the service, its address and the model at the top of the window, then type your key and press **Save key**. The window says where keys are kept: in the system keyring when one runs, otherwise only for this session. **Remove key** forgets it. What a service can do decides which buttons below are active; a greyed button says why in its tooltip.

## What it can do

- **Generate**: makes a picture from the text you write and places it as a new layer ("AI image"), or into a selected picture frame.
- **Remove background of the selected layer**: the answer becomes a layer mask, so nothing is lost and the mask can be edited or deleted.
- **Describe the selected layer** or **the whole picture**: the answer opens in a window you can copy from (for alt text or a file name). The document is not changed.
- **Change a picture**: edit the selected layer by an instruction, fill or erase what is selected, make the selected layer bigger (upscale) or extend it beyond its edges. The answer is always a new layer over the part that was sent; a fill or erase also gets a mask from the selection, so only the selected area is replaced.

## What is sent

Before anything leaves the program a confirmation window shows the service, its host, the model, the text and a small picture of exactly what is sent (only the layer or the part of the page that is needed). **Cancel** sends nothing. Every result is one undo step.

Agents connected through the [agent API](topic:agent-api) can prepare the same requests; you still press Send yourself.
