# fish completion for zalor
complete -c zalor -n __fish_use_subcommand -f -a 'login logout whoami me friends contacts rowstate groups labels chats history send typing read react recall sync tail icons backup help'
complete -c zalor -n '__fish_seen_subcommand_from icons' -f -a 'extract help'
complete -c zalor -n '__fish_seen_subcommand_from backup' -f -a 'decrypt help'
complete -c zalor -l help -d 'Show help'
