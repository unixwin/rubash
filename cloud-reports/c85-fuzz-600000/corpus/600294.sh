x=ab
{
  read -r v
  (
    (
      if [[ -n $x ]]; then
        case "$x" in
          a|b?)
            (( n+=1 ))
            printf '%s\n' "27:$x"
            (( n % 2 ))
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
      exit 3
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
