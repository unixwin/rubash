x=ab
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          case "$x" in
            a|b?)
              (( n+=1 ))
              printf '%s ' "18:$x:$1:$#"
              (( n % 2 ))
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      return 3
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
