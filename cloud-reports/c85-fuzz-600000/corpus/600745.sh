x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    (( $# == 0 )) && {
      set -o pipefail
      {
        (( n+=1 ))
        printf '%s ' "89:$x:$v" >&2
        [[ $x = a* ]]
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    return 0
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
