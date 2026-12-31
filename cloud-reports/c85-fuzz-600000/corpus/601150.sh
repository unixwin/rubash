x=by
{
  read -r v
  if ! false; then
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        x+=a
        (
          (
            x+=z
            printf '<%s>\n' "16:$?:$x" >&2
            [[ $x = a* ]]
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
        if (( i == 2 )); then continue 2; fi
      done
    done
  else
    echo "no:$x"
  fi
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
