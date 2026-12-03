# arm: real
# about: noclobber refusal (NOCLOBBER_REDIRECT) and the >| override
# gnu-source: redir.c:204 redirection_error NOCLOBBER_REDIRECT
set -C
echo a > f; echo "first=$?"
echo b > f; echo "second=$?"
echo c >| f; echo "force=$?"
read -r v < f; echo "content=$v"
