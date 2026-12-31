x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local v=$x
    set -o pipefail
    {
      {
        if (( $# == 0 )); then
          (( n+=1 ))
          printf '%s\0' "74:$x:$v"
          [[ $x = a* ]]
        else
          echo "no:$x"
        fi
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
trap - DEBUG
exit "$?"
