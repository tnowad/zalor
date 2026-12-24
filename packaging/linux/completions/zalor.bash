# bash completion for zalor
_zalor() {
    local cur=${COMP_WORDS[COMP_CWORD]}
    local commands="login logout whoami me friends contacts rowstate groups labels chats history send typing read react recall sync tail icons backup help"
    case $COMP_CWORD:${COMP_WORDS[1]} in
        1:*) mapfile -t COMPREPLY < <(compgen -W "$commands --help --version" -- "$cur") ;;
        2:icons) mapfile -t COMPREPLY < <(compgen -W "extract help" -- "$cur") ;;
        2:backup) mapfile -t COMPREPLY < <(compgen -W "decrypt help" -- "$cur") ;;
        *)
            compopt -o default 2>/dev/null
            COMPREPLY=()
            ;;
    esac
}
complete -F _zalor zalor
