x=ab
{
  read -r v
  v=$(
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "ERR:$?:$x" >&2' ERR
        (
          (
            case "$x$1" in
              a|b?)
                (( n+=1 ))
                printf '%s\n' "11:$?:$x"
                echo "err:$x" >&2
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          ) &
          wait "$!"
          echo "wait:$?"
        )
        trap - ERR
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  )
  echo "sub:$?:$v"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
