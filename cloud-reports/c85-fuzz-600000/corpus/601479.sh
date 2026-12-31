x=ab
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        case "$x" in
          a*)
            (( n+=1 ))
            printf '%s ' "15:$?:$x" >&2
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      return 3
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
