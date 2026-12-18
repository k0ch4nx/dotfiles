---@module "lazy"
---@type LazySpec
return {
    ---@module "vimdoc-ja"
    "vim-jp/vimdoc-ja",
    dependencies = {},
    event = { "VeryLazy" },
    build = "git reset --hard HEAD",
    init = function(plugin)
        local plugin_name = plugin.name
        local git_tasks = require("lazy.manage.task.git")

        if git_tasks.status._vimdoc_ja_wrapped then
            return
        end

        local orig = git_tasks.status.run

        local function run(self, opts)
            if self.plugin.name == plugin_name then
                local _, code = require("lazy.manage.process").exec({ "git", "checkout", "--", "doc/tags-ja" }, { cwd = self.plugin.dir })

                if code ~= 0 then
                    vim.notify(plugin_name .. ": failed to checkout doc/tags-ja (exit " .. code .. ")", vim.log.levels.WARN)
                end
            end

            return orig(self, opts)
        end

        git_tasks.status._vimdoc_ja_wrapped = true
        git_tasks.status.run = run
    end,
}
