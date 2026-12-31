x=ab
{
  for i in 1 2 3; do
    if [[ $x = b* ]]; then break; fi
    (
      set -m
      (
        case "$x$i" in
          a*|b*)
            printf '%s ' "81:$x"
            :
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      ) &
      wait "$!"
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
