shopt -s huponexit
{ tick watch & } 2>/dev/null
tick ready
{ sleep 2 & } 2>/dev/null
disown -h %-
exit
