use laravel::config::queue::{Queue, RedisQueue};
use laravel::config::{self, Env};
use laravel::time::ToSpan;

/// Configure the Redis queue connection with blocking pop (`block_for = 5s`) so workers
/// pick up queued jobs immediately without busy polling.
#[config::section]
fn queue(env: &Env) -> Queue {
    let mut queue = Queue::from_env(env);
    let mut redis_queue = RedisQueue::from_env(env);
    if env.get::<String>("REDIS_QUEUE_CONNECTION").is_none() {
        redis_queue = redis_queue.connection("queue");
    }
    redis_queue = redis_queue.block_for(5.seconds());
    queue.add_connection("redis", redis_queue);
    queue
}
