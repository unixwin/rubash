x=ab
[[ $x = a* ]] && {
  set -o pipefail
  {
    for i in 1 2 3; do
      for j in a b; do
        (( n+=1 ))
        printf '%s\n' "20:$x:$1:$#" >&2
        (( n % 2 ))
        if [[ $x = b* ]]; then continue 2; fi
        :
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
