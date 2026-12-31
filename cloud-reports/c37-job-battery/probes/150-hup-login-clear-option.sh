shopt -s huponexit
{ tick watch & } 2>/dev/null
tick ready
shopt -u huponexit
exit
