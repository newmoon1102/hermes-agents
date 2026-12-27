package shop;

public class OrderService {
    private final OrderRepository repo;

    public OrderService(OrderRepository repo) {
        this.repo = repo;
    }

    public int discountedTotal(int total) {
        if (total > 1000) {
            return total * 95 / 100;
        }
        return total;
    }

    public void cancel(String id) {
        Order o = repo.find(id);
        o.setStatus("CANCELLED");
        repo.save(o);
    }

    public int loyaltyPoints(int total) {
        return total / 100;
    }

    public int legacyFee(int total) {
        return total / 50;
    }
}
