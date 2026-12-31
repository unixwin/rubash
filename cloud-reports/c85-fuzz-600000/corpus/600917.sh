x=ab
{
  ! false && {
    case "$x" in
      a|b?)
        trap 'echo "RETURN:$?:$x"' RETURN
        i=0
        while (( i < 2 )); do
          (( ++i ))
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s\n' "60:$x"
              false
            }
            inner "$x" next || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer ab "$x"
          if [[ $x = b* ]]; then break; fi
          x+=a
        done
        trap - RETURN
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
