shopt -s extglob
for v in '' fern fernfern f
do
    case $v in
        @(|fern)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
