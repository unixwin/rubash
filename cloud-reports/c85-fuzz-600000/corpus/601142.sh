x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    v=$(
      {
        case "$x" in
          a*|b*)
            (
              (
                set -T
                trap 'echo "DEBUG:$?:$x"' DEBUG
                printf '%s ' "45:$x:$1:$#"
                false
                trap - DEBUG
              ) &
              wait -f "$!"
              echo "wait:$?"
            )
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
    return "$?"
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
