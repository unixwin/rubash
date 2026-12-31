x=ab
{
  read -r v
  for ((i=1;i<=2;i++)); do
    for j in a b; do
      (
        set -m
        (
          case "$x" in
            a|b?)
              printf '%s\n' "73:$x:$1:$#"
              false
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
      if (( i > 1 )); then continue 2; fi
      echo "iter:$?:$i"
    done
  done
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
