---@meta rexy
-- Type definitions for the Rexy terminal client's ui.lua.
-- Add this directory to `workspace.library` in your Lua language server
-- settings to get completion and type checks. Rexy never loads this file.

---@alias rexy.Color string A hex color such as "#9aa8bc", a terminal color name, a palette index such as "214", or "reset".
---@alias rexy.Role "working"|"success"|"warning"|"error"|"notice"|"muted"|"metadata"|"heading"|"link"|"code"
---@alias rexy.Placement "top"|"bottom"|"left"|"right"|"replace"
---@alias rexy.StoreValue string|number|boolean|table<string|integer, rexy.StoreValue>

---@class rexy.State
---@field workspace string?
---@field session string?
---@field model string?
---@field mode ("work"|"read_only"|"plan")?
---@field phase string
---@field working boolean
---@field transcript_lines integer
---@field columns integer
---@field rows integer

---@class rexy.SurfaceColors
---@field background rexy.Color?
---@field foreground rexy.Color?
---@field accent rexy.Color?
---@field muted rexy.Color?
---@field text rexy.Color?
---@field text_muted rexy.Color?
---@field menu_background rexy.Color?
---@field menu_border rexy.Color?
---@field field_background rexy.Color?
---@field selection_background rexy.Color?
---@field composer_background rexy.Color?
---@field message_background rexy.Color?
---@field message_border rexy.Color?

---@alias rexy.PanelStyle "plain"|"instrument"

---@class rexy.ThemeComponents
---@field header ("plain"|"instrument"|"ruler")?
---@field footer rexy.PanelStyle?
---@field menu { border: ("rounded"|"square"|"minimal"|"heavy")? }?
---@field composer { frame: ("rail"|"instrument"|"heavy")? }?
---@field activity { spinner: ("braille"|"line"|"segments"|"none")?, interval_ms: integer?, timer: rexy.PanelStyle? }?

---@class rexy.Theme
---@field preset ("default"|"flight-deck"|"mission-control"|"phosphor"|"blueprint"|"carbon"|"nostromo"|"expedition")?
---@field components rexy.ThemeComponents?
---@field metadata rexy.Color?
---@field markdown table?
---@field activity table?
---@field surface rexy.SurfaceColors?

---@class rexy.StyledSpan
---@field text string
---@field role rexy.Role?
---@field fg rexy.Color?
---@field bg rexy.Color?
---@field bold boolean?
---@field italic boolean?
---@field dim boolean?

---@alias rexy.Span string|rexy.StyledSpan
---@alias rexy.Line string|rexy.Span[]

---@class rexy.Panel
---@field placement rexy.Placement
---@field title string
---@field lines rexy.Line[]

---@class rexy.ActionRequest
---@field action string A built-in action name.
---@field arguments string?

---@class rexy.Choice
---@field value string Replaces the arguments typed so far.
---@field description string?

---@class rexy.Command
---@field description string
---@field takes_arguments boolean?
---@field run fun(arguments: string, state: rexy.State?): rexy.ActionRequest?
---Returns argument choices for Tab. Requires takes_arguments. Added in API version 2.
---@field complete (fun(typed: string, state: rexy.State?): (string|rexy.Choice)[]?)?

---@class rexy.ToolEvent
---@field kind "tool"
---@field name string
---@field outcome "succeeded"|"failed"|"unknown"

---@class rexy.EditEvent
---@field kind "edit"
---@field files string[]

---@class rexy.Events
---@field submit (fun(text: string, state: rexy.State?): string|false|nil)?
---@field turn_start fun(state: rexy.State)?
---@field turn_end fun(state: rexy.State)?
---@field session fun(state: rexy.State, previous_session: string?)?
---@field tool fun(event: rexy.ToolEvent, state: rexy.State?)?
---@field edit fun(event: rexy.EditEvent, state: rexy.State?)?

---@class rexy.AnnotatedMessage
---@field role "user"|"assistant"|"tool"|"edit"
---@field text string
---@field sequence integer

---@class rexy.Config
---@field layout { max_width: integer|"full"|nil }?
---@field transcript { user_alignment: ("left"|"right")?, tools: ("summary"|"expanded"|"hidden")?, activity_notices: boolean? }?
---@field composer { model_alignment: ("left"|"right")? }?
---@field theme rexy.Theme?
---@field commands table<string, rexy.Command>?
---@field keymaps table<string, string|false|table<string, string|false>>? Conversation maps, plus tables named edits, commands, queue, history, or palette.
---@field on rexy.Events?
---@field on_change fun(state: rexy.State, previous: rexy.State?)?
---@field panel (fun(state: rexy.State): rexy.Panel?)?
---@field panels table<string, fun(state: rexy.State): rexy.Panel?>?
---@field status (fun(state: rexy.State): rexy.Line?)?
---Lines under a transcript message. Added in API version 2.
---@field annotate (fun(message: rexy.AnnotatedMessage, state: rexy.State?): rexy.Line[]?)?

---@class rexy.Message
---@field role "user"|"assistant"|"tool"|"edit"
---@field text string
---@field at_ms integer?

---@class rexy.Edit
---@field id integer
---@field path string
---@field state "pending"|"applying"|"applied"|"rejected"|"stale"|"interrupted"
---@field detail string?

---@class rexy.Composer
local composer = {}

---Returns the current draft.
---@return string
function composer.text() end

---Replaces the draft.
---@param text string
function composer.set(text) end

---Inserts text at the cursor.
---@param text string
function composer.insert(text) end

---@class rexy.SelectItem
---@field label string
---@field detail string?

---@class rexy.PromptOptions
---@field prompt string? Dialog title.
---@field default string? Starting text for rexy.ui.input.

---@class rexy.Ui
local ui = {}

---Opens a list to choose from. Added in API version 2.
---@param items (string|rexy.SelectItem)[]
---@param options rexy.PromptOptions?
---@param on_choice fun(item: any, index: integer?)
function ui.select(items, options, on_choice) end

---Asks for one line of text. Added in API version 2.
---@param options rexy.PromptOptions?
---@param on_confirm fun(text: string?)
function ui.input(options, on_confirm) end

---@class rexy.Store
local store = {}

---@param key string
---@return rexy.StoreValue?
function store.get(key) end

---Sets a value. `nil` removes the key.
---@param key string
---@param value rexy.StoreValue?
function store.set(key, value) end

---@return string[]
function store.keys() end

---@class rexy
---@field composer rexy.Composer
---@field store rexy.Store
---@field ui rexy.Ui
---@field api_version integer The ui.lua API version. It increases when the API changes.
---@field version string The Rexy version.
rexy = {}

---Returns a readable description of a value.
---@param value any
---@return string
function rexy.inspect(value) end

---Returns recent transcript messages, oldest first. Added in API version 2.
---@param limit integer? 1 to 50, default 20.
---@return rexy.Message[]
function rexy.messages(limit) end

---Returns the latest assistant message text. Added in API version 2.
---@return string?
function rexy.last_reply() end

---Returns the reviewed edits for this workspace. Added in API version 2.
---@return rexy.Edit[]
function rexy.edits() end

---Shows a status message, or an error when `level` is "error".
---@param text string
---@param level ("info"|"error")?
function rexy.notify(text, level) end

---Adds a line to the Lua messages log. `print` does the same.
---@param ... any
function rexy.log(...) end

---Submits text as if the user typed it.
---@param text string
function rexy.send(text) end

---Runs a built-in action.
---@param name string
---@param arguments string?
function rexy.run(name, arguments) end

---Runs a callback once after a delay.
---@param milliseconds integer
---@param callback fun()
---@return integer id
function rexy.defer(milliseconds, callback) end

---Runs a callback repeatedly. The interval is at least 100 ms.
---@param milliseconds integer
---@param callback fun()
---@return integer id
function rexy.every(milliseconds, callback) end

---Cancels a timer.
---@param id integer
function rexy.cancel(id) end

---Loads a module from the `lua` directory next to ui.lua.
---@param name string
---@return any
function require(name) end
