x=ax
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*)
          (
            set -m
            (
              v=$(
                printf '%s ' "85:$x"
                false
              )
              echo "sub:$?:$v"
              exit "$?"
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} >>out 2>&1
echo "fd:$?"
cat out
