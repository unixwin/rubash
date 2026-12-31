# Resolve a global reference in the calling function's local scope
subject=day
declare -n lens=subject
f() { local subject=evening; lens=night; echo "$lens/$subject"; }
f
echo "$lens"
