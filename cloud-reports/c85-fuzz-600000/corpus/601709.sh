x=ab
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local -i n=$#
    for i in 1 2 3; do
      {
        [[ $x = a* ]] && {
          (( n+=1 ))
          printf '%s ' "27:$x:$1:$#"
          (exit 3)
        } || echo "fallback:$?"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if (( i == 2 )); then break; fi
      :
    done
    return 0
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
trap - DEBUG
exit "$?"
