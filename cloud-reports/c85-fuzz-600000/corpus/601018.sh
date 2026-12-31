x=by
{
  if ! false; then
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        x+=a
        (
          set -m
          (
            printf '%s\n' "85:$x"
            [[ $x = a* ]]
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        if (( i == 2 )); then break 2; fi
      done
    done
  else
    echo "no:$x"
  fi
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
