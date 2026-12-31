x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    if ! false; then
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      (( n+=1 ))
      printf '<%s>\n' "74:$x"
      false
      trap - DEBUG
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
