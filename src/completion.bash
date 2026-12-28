# With clap_complete 4.6.12, plain Bash can split a venue like ICML 2024
# into two arguments. Using -o filenames for quoting can append a slash
# if a directory has that name. ble.sh quotes words but can independently
# add a slash to an ID matching a directory. Keep clap_complete's own
# trailing slash for real directory candidates.
#
# After upgrades, bypass this adapter with source <(COMPLETE=bash pegma)
# in fresh Bash sessions with and without ble.sh. Retire each workaround
# when the cases in tests/commands.rs pass with the upstream callback.
# See bash_completion_distinguishes_literal_words_from_directories.
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    _pegma_complete() {
        local -
        set -f
        local -a COMP_WORDS=("${COMP_WORDS[@]}")
        local i word quote=${COMP_WORDS[COMP_CWORD]:0:1}
        # Readline passes an open quoted prefix in $2 without its first
        # quote. ble.sh may pass a fully quoted word even for escaped spaces.
        COMP_WORDS[COMP_CWORD]=$2
        for i in "${!COMP_WORDS[@]}"; do
            word=${COMP_WORDS[i]}
            case $word in
                \'*\'|\"*\") COMP_WORDS[i]=${word:1:${#word}-2} ;;
                *) COMP_WORDS[i]=${word//\\ / } ;;
            esac
        done
        _clap_complete_pegma "$1" "${COMP_WORDS[COMP_CWORD]}" "$3"
        if [[ ${BLE_VERSION-} ]]; then
            # ble.sh quotes replies itself, but normally tests each with -d.
            compopt -o ble/no-mark-directories 2>/dev/null || :
            return
        fi
        for i in "${!COMPREPLY[@]}"; do
            word=${COMPREPLY[i]}
            case $quote in
                "'") COMPREPLY[i]=${word//\'/"'\\''"} ;;
                '"')
                    word=${word//\\/\\\\}
                    word=${word//\"/\\\"}
                    word=${word//\$/\\\$}
                    COMPREPLY[i]=${word//\`/\\\`}
                    ;;
                *) printf -v 'COMPREPLY[i]' '%q' "$word" ;;
            esac
        done
    }
    complete -o nospace -o bashdefault -o nosort -F _pegma_complete pegma
fi
