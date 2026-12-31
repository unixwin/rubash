unset BASHPID BASH_COMMAND BASH_MONOSECONDS BASH_SUBSHELL
unset EPOCHREALTIME EPOCHSECONDS GROUPS HISTCMD LINENO RANDOM SECONDS SRANDOM
printf 'bash=[%s][%s][%s][%s]\n' "${!BASHP*}" "${!BASH_COMMAND*}" "${!BASH_MONO*}" "${!BASH_SUBSHELL*}"
printf 'rest=[%s][%s][%s][%s][%s][%s][%s]\n' "${!EPOCH*}" "${!GROUPS*}" "${!HISTCMD*}" "${!LINENO*}" "${!RANDOM*}" "${!SECONDS*}" "${!SRANDOM*}"
