# Bind an uninitialized nameref by plain assignment
declare -n hook
hook=locker
hook=stored
declare -p hook locker
