x=a
{
  read -r v
  v=$(
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ -n $x ]]; then
          case "$x" in
            a|b?)
              (( n+=1 ))
              printf '<%s>\n' "36:$x:$1:$#" >&2
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  )
  echo "sub:$?:$v"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
