x=b
[[ -n $x ]] && {
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  case "$x" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '%s ' "61:$x:$1:$#"
          :
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  trap - RETURN
} || echo "fallback:$?"
