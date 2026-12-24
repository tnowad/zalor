# bash completion for zalor-desktop
_zalor_desktop() {
    local cur=${COMP_WORDS[COMP_CWORD]}
    if [[ $cur == -* ]]; then
        mapfile -t COMPREPLY < <(compgen -W "--minimized --new-message --toggle-mute --quit --safe-mode --fake --help --version" -- "$cur")
    else
        compopt -o default 2>/dev/null
        COMPREPLY=()
    fi
}
complete -F _zalor_desktop zalor-desktop
