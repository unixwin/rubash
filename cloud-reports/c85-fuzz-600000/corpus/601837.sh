x=by
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*|b*)
          (
            set -m
            (
              (( n+=1 ))
              printf '%s\0' "26:$x" >&2
              (( n % 2 ))
              exit 3
            ) &
            wait %1
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} &>out
echo "fd:$?"
cat out
