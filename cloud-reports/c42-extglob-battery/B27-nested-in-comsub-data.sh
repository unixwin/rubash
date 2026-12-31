shopt -s extglob
for v in '' sun moon sky
do
    case $v in
        @($(printf sun)|moon)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
