x=a
[[ $x = a* ]] && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        case "$x" in
          [ab]*)
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            printf '%s\0' "58:$x:$1:$#" >&2
            (exit 2)
            trap - DEBUG
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return "$?"
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
