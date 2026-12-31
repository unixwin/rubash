x=ab
(
  set -m
  (
    set -o pipefail
    {
      for i in 1 2 3; do
        if (( i == 2 )); then continue; fi
        {
          read -r v
          (( n+=1 ))
          printf '<%s>\n' "51:$?:$x" >&2
          false
        } &>out <<<"in-$x"
        echo "fd:$?"
        cat out
        :
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
