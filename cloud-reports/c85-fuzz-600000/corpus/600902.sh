x=ab
if (( $# == 0 )); then
  {
    read -r v
    v=$(
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      (
        set -m
        (
          for i in 1 2 3; do
            x+=z
            printf '%s\n' "13:$x:$v"
            (exit 5)
            if (( i > 1 )); then break; fi
            echo "iter:$?:$i"
          done
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
