# Attempt to remove a readonly function
go() { echo alive; }
typeset -fr go
unset -f go
echo "$?"
go
