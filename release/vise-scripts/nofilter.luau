-- No Filter: takes the game's screen filters off. The vignette (the dark
-- edges and the darker top of the screen) and the colour filter (the warm
-- yellow/green tint over the picture) are off by default; film grain and lens
-- effects can go too. Each setting below is one filter.
--
-- How (game version 1.0.2.1): these filters are timecycle values. Every frame
-- the game takes them from the weather and then applies its timecycle
-- modifiers on top. VISE::_SET_TIMECYCLE_VAR_OVERRIDE holds a value at a
-- script's own, after the game's modifiers, every frame, until the script
-- clears it. This script holds each filter you switch off at its neutral
-- value and gives it back to the game when you switch it on again: change a
-- setting and save the file, and VISE reloads it at once.
--
-- Needs a VISE with the timecycle natives (newer than v0.3.2). Without them,
-- one log line says so and the script does nothing.
--
-- vise.log lines start with "nofilter: ". At the start, one line per setting:
-- off, or left to the game; two seconds later the game's own values that
-- differ from the held ones. Every five minutes, the game's own values again.

-- Settings: change a value and save the file; VISE reloads the script.
local SETTINGS = {
	-- The dark edges and the darker top of the screen: the game's screen
	-- gradient and its vignette.
	-- true: off. false: the game's.
	vignette = true,

	-- The colour filter: the warm yellow/green tint the game's colour
	-- temperature puts over the picture.
	-- true: off, plain colours. false: the game's tint.
	colour_filter = true,

	-- Film grain, which some of the game's screen effects add.
	-- true: off. false: the game's grain.
	film_grain = false,

	-- Lens effects, which some of the game's screen effects add: colour
	-- fringes at the edges (chromatic aberration) and lens distortion.
	-- true: off. false: the game's lens effects.
	lens_effects = false,
}

local LOG = "nofilter: "
local SET = "VISE::_SET_TIMECYCLE_VAR_OVERRIDE"
local CLEAR = "VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE"
local GET = "VISE::_GET_TIMECYCLE_VAR"
local REASSERT_S = 2 -- how often the overrides are set again (a reload's cleanup may clear them)
local REPORT_S = 300 -- how often the game's own values are logged
local PER_LINE = 4 -- values per log line (vise.log cuts long lines)

-- Each setting and the timecycle values it holds, by their names in the
-- game's timecycle files, with the value that switches the filter off.
type Hold = { name: string, value: number }
type Filter = { setting: string, default: boolean, holds: { Hold } }
local function h(name: string, value: number): Hold
	return { name = name, value = value }
end
local FILTERS: { Filter } = {
	{
		setting = "vignette",
		default = true,
		holds = {
			h("postfx_vignette_intensity", 0),
			-- The screen gradient: a colour multiplier for the top, middle and
			-- bottom of the screen (1 = none), and a dynamic darkening of the
			-- edges the game's effects switch on (0 = none).
			h("postfx_grad_top_col_mult", 1),
			h("postfx_grad_middle_col_mult", 1),
			h("postfx_grad_bottom_col_mult", 1),
			h("postfx_grad_top_dynamic_mult", 0),
			h("postfx_grad_middle_dynamic_mult", 0),
			h("postfx_grad_bot_dynamic_mult", 0),
			h("postfx_grad_left_dynamic_mult", 0),
			h("postfx_grad_center_dynamic_mult", 0),
			h("postfx_grad_right_dynamic_mult", 0),
			h("postfx_grad_dynamic_contrast_heuristic_enable", 0),
		},
	},
	{
		setting = "colour_filter",
		default = true,
		holds = { h("color_temperature_target", 0), h("color_temperature_tint", 0) },
	},
	{ setting = "film_grain", default = false, holds = { h("postfx_noise", 0) } },
	{
		setting = "lens_effects",
		default = false,
		holds = {
			h("chrom_aberration_coeff", 0),
			h("chrom_aberration_coeff2", 0),
			h("lens_dist_coeff", 0),
			h("lens_dist_cube_coeff", 0),
		},
	},
}

local function log(m: string)
	vise.log(LOG .. m)
end

local warned: { [string]: boolean } = {}
local function call(name: string, sig: string, ...: any): (boolean, any)
	local ok, a = pcall(vise.native.call, name, sig, ...)
	if not ok then
		if not warned[name] then
			warned[name] = true
			log(name .. " failed: " .. tostring(a))
		end
		return false, nil
	end
	return true, a
end

local function setting(name: string, default: boolean): boolean
	local v = (SETTINGS :: any)[name]
	if type(v) == "boolean" then
		return v
	end
	log("setting " .. name .. " should be true or false: using " .. tostring(default))
	return default
end

local function number(v: any): string
	if type(v) ~= "number" then
		return "?"
	elseif v ~= v then
		return "none"
	end
	return string.format("%.2f", v)
end

-- A name without its "postfx_" start, to keep log lines short.
local function short(name: string): string
	return (string.gsub(name, "^postfx_", ""))
end

-- Logs `parts` after `head`, PER_LINE a line.
local function log_list(head: string, parts: { string })
	for i = 1, #parts, PER_LINE do
		log(head .. table.concat(parts, ", ", i, math.min(i + PER_LINE - 1, #parts)))
	end
end

-- The values to hold, in setting order.
type Var = { name: string, hash: number, value: number, filter: string }
local wanted: { Var } = {}
local on_names: { string } = {}
local off_count: { [string]: number } = {}
for _, f in FILTERS do
	if setting(f.setting, f.default) then
		off_count[f.setting] = #f.holds
		for _, hold in f.holds do
			table.insert(wanted, { name = hold.name, hash = vise.joaat(hold.name), value = hold.value, filter = f.setting })
		end
	else
		table.insert(on_names, f.setting)
	end
end

local held: { [number]: boolean } = {} -- hashes this script holds now
local started = false
local stopped = false -- no timecycle natives in this VISE
local since_set = 0
local since_report = 0
local reported = false -- the start report, at the first hold after the start

-- The game's own values that differ from the held ones, as "name value".
local function differing(game: { [number]: number }): { string }
	local parts = {}
	for _, v in wanted do
		local g = game[v.hash]
		if held[v.hash] and g ~= nil and math.abs(g - v.value) >= 0.005 then
			table.insert(parts, short(v.name) .. " " .. number(g))
		end
	end
	return parts
end

-- The game's own value of every held value, by hash.
local function read_game(): { [number]: number }
	local game = {}
	for _, v in wanted do
		if held[v.hash] then
			local ok, g = call(GET, "u32->f32", v.hash)
			if ok and type(g) == "number" then
				game[v.hash] = g
			end
		end
	end
	return game
end

-- Sets every wanted value; on the first pass, says what each setting did.
local function hold_all(first: boolean)
	local game: { [number]: number } = {} -- only to tell a missing value
	for _, v in wanted do
		if first then
			local ok, g = call(GET, "u32->f32", v.hash)
			if not ok then
				stopped = true
				log("this VISE has no timecycle overrides (" .. GET .. "): nothing to do")
				return
			end
			game[v.hash] = g
		end
		local ok, set = call(SET, "u32,f32->b", v.hash, v.value)
		if not ok then
			stopped = true
			log("this VISE has no timecycle overrides (" .. SET .. "): nothing to do")
			return
		end
		if set then
			held[v.hash] = true
		elseif first or held[v.hash] then
			local g = game[v.hash]
			log(v.filter .. ": " .. v.name .. " could not be held ("
				.. (if g ~= nil and g ~= g then "the game has no such value" else "no free override") .. ")")
			held[v.hash] = nil
		end
	end
	if not first then
		return
	end
	for _, f in FILTERS do
		local n = off_count[f.setting]
		if n then
			local got = 0
			for _, v in wanted do
				if v.filter == f.setting and held[v.hash] then
					got += 1
				end
			end
			log(f.setting .. " off: " .. got .. " of " .. n .. " values held")
		end
	end
	for _, name in on_names do
		log(name .. ": left to the game")
	end
end

-- Logs the game's own values that differ from the held ones. Read while this
-- script holds them, so VISE gives the game's values: just after an override
-- is cleared (a reload, another script), the frame still has the old value.
local function report(head: string)
	local parts = differing(read_game())
	if #parts == 0 then
		log(head .. "the same as held")
	else
		log_list(head, parts)
	end
end

vise.on_tick(function(dt: number)
	if stopped or not vise.native.available() then
		return
	end
	if not started then
		started = true
		if #wanted == 0 then
			log("every filter is left to the game")
			stopped = true
			return
		end
		hold_all(true)
		return
	end
	since_set += dt
	since_report += dt
	if since_set >= REASSERT_S then
		since_set = 0
		hold_all(false)
		if not reported then
			reported = true
			report("the game had: ")
		end
	end
	if since_report >= REPORT_S then
		since_report = 0
		report("the game's own values now: ")
	end
end)

-- Gives the values back to the game when the file is saved again or removed.
-- On a reload the new version sets its own on its first ticks.
vise.on_unload(function(reason: string)
	if reason == "shutdown" then
		return -- natives are unavailable, and the game is closing anyway
	end
	for hash in held do
		pcall(vise.native.call, CLEAR, "u32->b", hash)
	end
	held = {}
end)
