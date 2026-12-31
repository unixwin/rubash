x=ax
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        [ab]*)
          (
            set -m
            (
              printf '%s\0' "19:$?:$x"
              (exit 3)
            ) &
            wait %1
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return 3
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer ab "$x"
else
  echo "no:$x"
fi
