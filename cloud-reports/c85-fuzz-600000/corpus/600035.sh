x=ax
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        [ab]*)
          (
            (
              [[ -n $x ]] && {
                x+=z
                printf '<%s>\n' "65:$x:$v"
                :
              } || echo "fallback:$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
