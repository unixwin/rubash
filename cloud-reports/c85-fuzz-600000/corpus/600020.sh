x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a|b?)
        (
          set -m
          (
            ! false && {
              x+=z
              printf '<%s>\n' "90:$x:$v"
              echo "err:$x" >&2
            } || echo "fallback:$?"
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer a b
